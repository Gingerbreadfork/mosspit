//! Turns events into the run state the UI shows.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::event::{BackendEvent, EndReason};
use crate::ids::{RequestId, ToolCallId};

/// What a bot is doing right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RunState {
    /// No turn is running and the last result has been read.
    #[default]
    Idle,
    Thinking,
    /// A tool has started and not finished.
    Tool,
    /// A request is open.
    Waiting,
    /// A turn ended normally and hasn't been read yet.
    Done,
    Error,
    /// Stop was sent and nothing confirmed it in time.
    StopUnconfirmed,
}

/// Everything that can change the run state.
#[derive(Clone, Copy, Debug)]
pub enum Input<'a> {
    Event(&'a BackendEvent),
    /// The user's message was sent and a turn is starting.
    Submitted,
    StopRequested,
    /// No confirming event arrived in time after a stop request in this turn, as `turn` counts
    /// them. It does nothing to a later turn.
    StopTimedOut {
        turn: u64,
    },
    /// The connection dropped and the turn couldn't be resumed.
    ConnectionLost,
    /// The user opened the session and saw the result.
    Read,
}

/// Tracks one bot's turn and derives its run state.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunTracker {
    active: bool,
    /// How many turns have started.
    turns: u64,
    /// The state shown while no turn is active.
    resting: RunState,
    tools: BTreeSet<ToolCallId>,
    requests: BTreeSet<RequestId>,
    stopping: bool,
    stop_timed_out: bool,
    /// The last tool call of the running turn failed.
    strained: bool,
    /// How many tool calls of the running turn have worked.
    worked: u32,
}

impl RunTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// A tracker for a session loaded from storage. No turn can still be running,
    /// so a state that needs one comes back as idle.
    pub fn at_rest(state: RunState) -> Self {
        let resting = match state {
            RunState::Done | RunState::Error => state,
            _ => RunState::Idle,
        };
        Self {
            resting,
            ..Self::default()
        }
    }

    /// True while a turn is running.
    pub fn active(&self) -> bool {
        self.active
    }

    /// The number of the last turn started, which tells it from the ones before and after.
    pub fn turn(&self) -> u64 {
        self.turns
    }

    pub fn state(&self) -> RunState {
        if !self.active {
            self.resting
        } else if self.stop_timed_out {
            RunState::StopUnconfirmed
        } else if !self.requests.is_empty() {
            RunState::Waiting
        } else if !self.tools.is_empty() {
            RunState::Tool
        } else {
            RunState::Thinking
        }
    }

    /// True from a stop request until the turn ends or the stop times out.
    pub fn stopping(&self) -> bool {
        self.stopping
    }

    /// Applies one input and returns the state afterwards.
    pub fn apply(&mut self, input: Input<'_>) -> RunState {
        match input {
            Input::Submitted => self.start(),
            Input::StopRequested => {
                if self.active {
                    self.stopping = true;
                }
            }
            Input::StopTimedOut { turn } => {
                if self.active && self.stopping && turn == self.turns {
                    self.stopping = false;
                    self.stop_timed_out = true;
                }
            }
            Input::ConnectionLost => {
                if self.active {
                    self.finish(RunState::Error);
                }
            }
            Input::Read => {
                if !self.active && self.resting == RunState::Done {
                    self.resting = RunState::Idle;
                }
            }
            Input::Event(event) => self.apply_event(event),
        }
        self.state()
    }

    fn apply_event(&mut self, event: &BackendEvent) {
        if let BackendEvent::TurnStarted = event {
            if !self.active {
                self.start();
            }
            return;
        }
        // Late events from a turn that already ended must not change the state.
        if !self.active {
            return;
        }
        match event {
            BackendEvent::ToolStarted { id, .. } => {
                self.tools.insert(id.clone());
            }
            BackendEvent::ToolFinished { id, ok, .. } => {
                self.tools.remove(id);
                self.strained = !ok;
                if *ok {
                    self.worked += 1;
                }
            }
            BackendEvent::RequestOpened { id, .. } => {
                self.requests.insert(id.clone());
            }
            BackendEvent::RequestClosed { id, .. } => {
                self.requests.remove(id);
            }
            BackendEvent::TurnEnded { reason } => {
                let resting = match reason {
                    EndReason::Completed | EndReason::Truncated => RunState::Done,
                    EndReason::Stopped => RunState::Idle,
                };
                self.finish(resting);
            }
            BackendEvent::Error { .. } => self.finish(RunState::Error),
            BackendEvent::TurnStarted
            | BackendEvent::UserMessage { .. }
            | BackendEvent::Text { .. }
            | BackendEvent::Reasoning { .. }
            | BackendEvent::ToolProgress { .. }
            | BackendEvent::Usage(_)
            | BackendEvent::Gap
            | BackendEvent::IdentityChanged { .. }
            | BackendEvent::TakenBack { .. }
            | BackendEvent::Interjected { .. }
            | BackendEvent::Settled { .. }
            | BackendEvent::Read
            | BackendEvent::Charged { .. }
            | BackendEvent::StartedFresh
            | BackendEvent::Continued
            | BackendEvent::Moved { .. }
            | BackendEvent::Passed { .. }
            | BackendEvent::NotPassed { .. } => {}
        }
    }

    /// Whether the turn is still running after its last tool call failed. A later tool call
    /// that works clears it.
    pub fn strained(&self) -> bool {
        self.active && self.strained
    }

    /// How many tool calls of the running turn have worked so far. Zero when no turn runs.
    pub fn worked(&self) -> u32 {
        if self.active { self.worked } else { 0 }
    }

    /// Whether a tool call of the running turn has started and not finished.
    pub fn tools_running(&self) -> bool {
        !self.tools.is_empty()
    }

    fn start(&mut self) {
        self.clear();
        self.active = true;
        self.turns += 1;
    }

    fn finish(&mut self, resting: RunState) {
        self.clear();
        self.resting = resting;
    }

    fn clear(&mut self) {
        self.active = false;
        self.resting = RunState::Idle;
        self.tools.clear();
        self.requests.clear();
        self.stopping = false;
        self.stop_timed_out = false;
        self.strained = false;
        self.worked = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{RequestKind, RequestOutcome, Usage};

    /// An owned stand-in for `Input` so scenarios can be written as plain data.
    enum Step {
        Ev(BackendEvent),
        Submitted,
        StopRequested,
        StopTimedOut,
        ConnectionLost,
        Read,
    }

    impl Step {
        /// The input as it reaches a tracker whose last turn is `turn`.
        fn input(&self, turn: u64) -> Input<'_> {
            match self {
                Step::Ev(event) => Input::Event(event),
                Step::Submitted => Input::Submitted,
                Step::StopRequested => Input::StopRequested,
                Step::StopTimedOut => Input::StopTimedOut { turn },
                Step::ConnectionLost => Input::ConnectionLost,
                Step::Read => Input::Read,
            }
        }
    }

    use RunState::{Done, Error, Idle, StopUnconfirmed, Thinking, Tool, Waiting};
    use Step::{ConnectionLost, Read, StopRequested, StopTimedOut, Submitted};

    fn turn_started() -> Step {
        Step::Ev(BackendEvent::TurnStarted)
    }

    fn text() -> Step {
        Step::Ev(BackendEvent::Text { delta: "hi".into() })
    }

    fn reasoning() -> Step {
        Step::Ev(BackendEvent::Reasoning { delta: "hm".into() })
    }

    fn usage() -> Step {
        Step::Ev(BackendEvent::Usage(Usage::default()))
    }

    fn gap() -> Step {
        Step::Ev(BackendEvent::Gap)
    }

    fn identity_changed() -> Step {
        Step::Ev(BackendEvent::IdentityChanged {
            role: Some("Reviews code".into()),
            instructions: true,
        })
    }

    fn tool_started(id: &str) -> Step {
        Step::Ev(BackendEvent::ToolStarted {
            id: id.into(),
            name: "shell".into(),
            input: "ls".into(),
        })
    }

    fn tool_progress(id: &str) -> Step {
        Step::Ev(BackendEvent::ToolProgress {
            id: id.into(),
            output: "...".into(),
        })
    }

    fn tool_finished(id: &str) -> Step {
        Step::Ev(BackendEvent::ToolFinished {
            id: id.into(),
            ok: true,
            summary: "done".into(),
        })
    }

    fn tool_failed(id: &str) -> Step {
        Step::Ev(BackendEvent::ToolFinished {
            id: id.into(),
            ok: false,
            summary: "exit 1".into(),
        })
    }

    #[test]
    fn a_failed_tool_strains_the_turn_until_a_tool_works_or_the_turn_ends() {
        let mut tracker = RunTracker::new();
        let mut strained = |step: Step| {
            tracker.apply(step.input(tracker.turn()));
            tracker.strained()
        };
        assert!(!strained(Submitted));
        assert!(!strained(tool_started("a")));
        assert!(strained(tool_failed("a")));
        // Thinking it over and starting again doesn't clear it.
        assert!(strained(reasoning()));
        assert!(strained(tool_started("b")));
        assert!(!strained(tool_finished("b")));
        assert!(strained(tool_failed("c")));
        assert!(!strained(Step::Ev(BackendEvent::TurnEnded {
            reason: EndReason::Completed
        })));

        // A failure that arrives after the turn has ended strains nothing.
        assert!(!strained(tool_failed("d")));
        // A new turn starts unstrained, and an error ends the strain too.
        assert!(!strained(Submitted));
        assert!(strained(tool_failed("e")));
        assert!(!strained(Step::Ev(BackendEvent::Error {
            message: "lost".into(),
            code: None
        })));
    }

    #[test]
    fn tool_calls_that_work_are_counted_for_the_running_turn_only() {
        let mut tracker = RunTracker::new();
        let mut worked = |step: Step| {
            tracker.apply(step.input(tracker.turn()));
            tracker.worked()
        };
        assert_eq!(worked(Submitted), 0);
        assert_eq!(worked(tool_started("a")), 0);
        assert_eq!(worked(tool_finished("a")), 1);
        assert_eq!(worked(tool_failed("b")), 1);
        assert_eq!(worked(tool_finished("c")), 2);
        assert_eq!(
            worked(Step::Ev(BackendEvent::TurnEnded {
                reason: EndReason::Completed
            })),
            0
        );
        assert_eq!(worked(tool_finished("d")), 0);
        assert_eq!(worked(Submitted), 0);
    }

    fn request_opened(id: &str) -> Step {
        Step::Ev(BackendEvent::RequestOpened {
            id: id.into(),
            kind: RequestKind::Approval,
            summary: "Run ls?".into(),
            command: Some("ls".into()),
            choices: vec!["yes".into(), "no".into()],
            flagged: false,
        })
    }

    fn request_closed(id: &str) -> Step {
        Step::Ev(BackendEvent::RequestClosed {
            id: id.into(),
            outcome: RequestOutcome::Allowed,
        })
    }

    fn ended(reason: EndReason) -> Step {
        Step::Ev(BackendEvent::TurnEnded { reason })
    }

    fn error() -> Step {
        Step::Ev(BackendEvent::Error {
            message: "boom".into(),
            code: Some(500),
        })
    }

    /// Each step is an input, the state after it and `stopping()` after it.
    type Scenario = (&'static str, Vec<(Step, RunState, bool)>);

    fn scenarios() -> Vec<Scenario> {
        vec![
            (
                "submit then complete",
                vec![
                    (Submitted, Thinking, false),
                    (text(), Thinking, false),
                    (reasoning(), Thinking, false),
                    (usage(), Thinking, false),
                    (gap(), Thinking, false),
                    (identity_changed(), Thinking, false),
                    (ended(EndReason::Completed), Done, false),
                    (identity_changed(), Done, false),
                    (Read, Idle, false),
                ],
            ),
            (
                "truncated gives done",
                vec![
                    (Submitted, Thinking, false),
                    (ended(EndReason::Truncated), Done, false),
                ],
            ),
            (
                "stopped gives idle",
                vec![
                    (Submitted, Thinking, false),
                    (ended(EndReason::Stopped), Idle, false),
                ],
            ),
            (
                "turn started without submit",
                vec![
                    (turn_started(), Thinking, false),
                    (ended(EndReason::Completed), Done, false),
                ],
            ),
            (
                "turn started during a turn changes nothing",
                vec![
                    (Submitted, Thinking, false),
                    (tool_started("t1"), Tool, false),
                    (StopRequested, Tool, true),
                    (turn_started(), Tool, true),
                    (tool_finished("t1"), Thinking, true),
                ],
            ),
            (
                "submit during a turn starts it afresh",
                vec![
                    (Submitted, Thinking, false),
                    (tool_started("t1"), Tool, false),
                    (request_opened("r1"), Waiting, false),
                    (StopRequested, Waiting, true),
                    (Submitted, Thinking, false),
                ],
            ),
            (
                "tool runs and finishes",
                vec![
                    (Submitted, Thinking, false),
                    (tool_started("t1"), Tool, false),
                    (tool_progress("t1"), Tool, false),
                    (text(), Tool, false),
                    (tool_finished("t1"), Thinking, false),
                ],
            ),
            (
                "duplicate tool events",
                vec![
                    (Submitted, Thinking, false),
                    (tool_started("t1"), Tool, false),
                    (tool_started("t1"), Tool, false),
                    (tool_finished("t1"), Thinking, false),
                    (tool_finished("t1"), Thinking, false),
                ],
            ),
            (
                "two tools overlap",
                vec![
                    (Submitted, Thinking, false),
                    (tool_started("t1"), Tool, false),
                    (tool_started("t2"), Tool, false),
                    (tool_finished("t1"), Tool, false),
                    (tool_finished("t2"), Thinking, false),
                ],
            ),
            (
                "unknown tool finishing is harmless",
                vec![
                    (Submitted, Thinking, false),
                    (tool_finished("t9"), Thinking, false),
                    (request_closed("r9"), Thinking, false),
                ],
            ),
            (
                "duplicate request events",
                vec![
                    (Submitted, Thinking, false),
                    (request_opened("r1"), Waiting, false),
                    (request_opened("r1"), Waiting, false),
                    (request_closed("r1"), Thinking, false),
                    (request_closed("r1"), Thinking, false),
                ],
            ),
            (
                "request opened while a tool runs",
                vec![
                    (Submitted, Thinking, false),
                    (tool_started("t1"), Tool, false),
                    (request_opened("r1"), Waiting, false),
                    (request_closed("r1"), Tool, false),
                    (tool_finished("t1"), Thinking, false),
                ],
            ),
            (
                "tool finishes while a request is open",
                vec![
                    (Submitted, Thinking, false),
                    (tool_started("t1"), Tool, false),
                    (request_opened("r1"), Waiting, false),
                    (tool_finished("t1"), Waiting, false),
                    (request_closed("r1"), Thinking, false),
                ],
            ),
            (
                "stop confirmed",
                vec![
                    (Submitted, Thinking, false),
                    (tool_started("t1"), Tool, false),
                    (StopRequested, Tool, true),
                    (StopRequested, Tool, true),
                    (ended(EndReason::Stopped), Idle, false),
                ],
            ),
            (
                "stop timed out then the turn ends",
                vec![
                    (Submitted, Thinking, false),
                    (request_opened("r1"), Waiting, false),
                    (StopRequested, Waiting, true),
                    (StopTimedOut, StopUnconfirmed, false),
                    (request_closed("r1"), StopUnconfirmed, false),
                    (tool_started("t1"), StopUnconfirmed, false),
                    (StopTimedOut, StopUnconfirmed, false),
                    (ended(EndReason::Stopped), Idle, false),
                ],
            ),
            (
                "stop timed out then an error",
                vec![
                    (Submitted, Thinking, false),
                    (StopRequested, Thinking, true),
                    (StopTimedOut, StopUnconfirmed, false),
                    (error(), Error, false),
                ],
            ),
            (
                "stop timed out then a new submit",
                vec![
                    (Submitted, Thinking, false),
                    (StopRequested, Thinking, true),
                    (StopTimedOut, StopUnconfirmed, false),
                    (Submitted, Thinking, false),
                ],
            ),
            (
                "stop timed out then connection lost",
                vec![
                    (Submitted, Thinking, false),
                    (StopRequested, Thinking, true),
                    (StopTimedOut, StopUnconfirmed, false),
                    (ConnectionLost, Error, false),
                ],
            ),
            (
                "stop timeout without a stop request is ignored",
                vec![
                    (Submitted, Thinking, false),
                    (StopTimedOut, Thinking, false),
                ],
            ),
            (
                "stop inputs with no turn are ignored",
                vec![
                    (StopRequested, Idle, false),
                    (StopTimedOut, Idle, false),
                    (Submitted, Thinking, false),
                    (ended(EndReason::Completed), Done, false),
                    (StopRequested, Done, false),
                    (StopTimedOut, Done, false),
                ],
            ),
            (
                "error mid-tool",
                vec![
                    (Submitted, Thinking, false),
                    (tool_started("t1"), Tool, false),
                    (request_opened("r1"), Waiting, false),
                    (StopRequested, Waiting, true),
                    (error(), Error, false),
                    (tool_finished("t1"), Error, false),
                    (request_closed("r1"), Error, false),
                    (Read, Error, false),
                    (Submitted, Thinking, false),
                ],
            ),
            (
                "error cleared by turn started",
                vec![
                    (Submitted, Thinking, false),
                    (error(), Error, false),
                    (turn_started(), Thinking, false),
                ],
            ),
            (
                "connection lost mid-turn",
                vec![
                    (Submitted, Thinking, false),
                    (tool_started("t1"), Tool, false),
                    (ConnectionLost, Error, false),
                    (Submitted, Thinking, false),
                ],
            ),
            (
                "connection lost with no turn is ignored",
                vec![
                    (ConnectionLost, Idle, false),
                    (Submitted, Thinking, false),
                    (ended(EndReason::Completed), Done, false),
                    (ConnectionLost, Done, false),
                ],
            ),
            (
                "late events after the turn ended",
                vec![
                    (Submitted, Thinking, false),
                    (ended(EndReason::Completed), Done, false),
                    (text(), Done, false),
                    (reasoning(), Done, false),
                    (tool_started("t1"), Done, false),
                    (tool_progress("t1"), Done, false),
                    (tool_finished("t1"), Done, false),
                    (request_opened("r1"), Done, false),
                    (request_closed("r1"), Done, false),
                    (usage(), Done, false),
                    (gap(), Done, false),
                    (ended(EndReason::Stopped), Done, false),
                    (error(), Done, false),
                    (Read, Idle, false),
                ],
            ),
            (
                "late events while idle",
                vec![
                    (tool_started("t1"), Idle, false),
                    (request_opened("r1"), Idle, false),
                    (ended(EndReason::Completed), Idle, false),
                    (error(), Idle, false),
                    (Submitted, Thinking, false),
                ],
            ),
            (
                "late events after an error",
                vec![
                    (Submitted, Thinking, false),
                    (error(), Error, false),
                    (text(), Error, false),
                    (ended(EndReason::Completed), Error, false),
                ],
            ),
            (
                "read in every state",
                vec![
                    (Read, Idle, false),
                    (Submitted, Thinking, false),
                    (Read, Thinking, false),
                    (tool_started("t1"), Tool, false),
                    (Read, Tool, false),
                    (request_opened("r1"), Waiting, false),
                    (Read, Waiting, false),
                    (StopRequested, Waiting, true),
                    (StopTimedOut, StopUnconfirmed, false),
                    (Read, StopUnconfirmed, false),
                    (ended(EndReason::Completed), Done, false),
                    (Read, Idle, false),
                    (Read, Idle, false),
                    (Submitted, Thinking, false),
                    (error(), Error, false),
                    (Read, Error, false),
                ],
            ),
        ]
    }

    #[test]
    fn scenarios_give_expected_states() {
        for (name, steps) in scenarios() {
            let mut tracker = RunTracker::new();
            for (index, (step, state, stopping)) in steps.iter().enumerate() {
                let got = tracker.apply(step.input(tracker.turn()));
                assert_eq!(got, *state, "{name}: state after step {index}");
                assert_eq!(
                    tracker.state(),
                    *state,
                    "{name}: state() after step {index}"
                );
                assert_eq!(
                    tracker.stopping(),
                    *stopping,
                    "{name}: stopping after step {index}"
                );
            }
        }
    }

    #[test]
    fn a_stop_that_timed_out_counts_only_in_its_own_turn() {
        let mut tracker = RunTracker::new();
        tracker.apply(Input::Submitted);
        let first = tracker.turn();
        tracker.apply(Input::StopRequested);
        tracker.apply(Input::Event(&BackendEvent::TurnEnded {
            reason: EndReason::Stopped,
        }));
        tracker.apply(Input::Submitted);
        tracker.apply(Input::StopRequested);
        assert_ne!(tracker.turn(), first);

        assert_eq!(tracker.apply(Input::StopTimedOut { turn: first }), Thinking);
        assert!(tracker.stopping());
        let turn = tracker.turn();
        assert_eq!(tracker.apply(Input::StopTimedOut { turn }), StopUnconfirmed);
    }

    #[test]
    fn new_tracker_is_idle() {
        let tracker = RunTracker::new();
        assert_eq!(tracker.state(), Idle);
        assert!(!tracker.stopping());
    }

    #[test]
    fn serde_round_trip_mid_turn() {
        let mut tracker = RunTracker::new();
        for step in [
            Submitted,
            tool_started("t1"),
            tool_started("t2"),
            request_opened("r1"),
            StopRequested,
        ] {
            tracker.apply(step.input(tracker.turn()));
        }
        let json = serde_json::to_string(&tracker).unwrap();
        let mut back: RunTracker = serde_json::from_str(&json).unwrap();
        assert_eq!(back, tracker);
        assert_eq!(back.state(), Waiting);
        assert!(back.stopping());

        assert_eq!(back.apply(request_closed("r1").input(1)), Tool);
        assert_eq!(back.apply(tool_finished("t1").input(1)), Tool);
        assert_eq!(back.apply(tool_finished("t2").input(1)), Thinking);
    }
}
