//! The app's log: one function per kind of event, each taking only ids, kinds, counts, status
//! codes, checked versions and words from a fixed list. Nothing a person, a model or a server
//! wrote has a way in. The events go through `tracing`, and the shell decides where they go.

use std::fmt::{self, Write as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::panic::PanicHookInfo;

use reqwest::Url;
use serde::Deserialize;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber, error, info, warn};
use ts_rs::TS;

use crate::backend::{BackendError, BackendKind};
use crate::engine::EngineError;
use crate::ids::{BackendId, ScheduleId, SessionId};
use crate::notify::NoticeKind;

/// Every event's target starts with this. Events from any other crate are never written.
pub const TARGET_PREFIX: &str = "mosspit::";
/// The longest a window error's message may be once cleaned.
pub const WINDOW_ERROR_LENGTH: usize = 300;

const UNKNOWN: &str = "unknown";
const HIDDEN: &str = "…";

// The facts at start

/// A version number, such as "0.23.4". Anything that doesn't look like one is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version(String);

impl Version {
    /// Numbers separated by dots, with an optional suffix such as "-rc.1".
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let (numbers, suffix) = match text.find(['-', '+', '~']) {
            Some(at) => (&text[..at], Some(&text[at + 1..])),
            None => (text, None),
        };
        let numbers_ok = numbers.split('.').all(|part| {
            !part.is_empty() && part.len() <= 9 && part.bytes().all(|b| b.is_ascii_digit())
        });
        let suffix_ok = suffix.is_none_or(|suffix| {
            !suffix.is_empty()
                && suffix.len() <= 16
                && suffix
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        });
        (numbers_ok && suffix_ok && text.len() <= 32).then(|| Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A short lowercase name the system gives itself, such as an os-release `ID`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemWord(String);

impl SystemWord {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_matches('"');
        let plain = text.chars().all(|c| c.is_ascii_lowercase() || c == '-');
        (!text.is_empty() && plain && text.len() <= 32).then(|| Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// How this copy of Mosspit was installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Install {
    Deb,
    Rpm,
    AppImage,
    Flatpak,
    Development,
    Unknown,
}

impl Install {
    fn name(self) -> &'static str {
        match self {
            Self::Deb => "deb",
            Self::Rpm => "rpm",
            Self::AppImage => "appimage",
            Self::Flatpak => "flatpak",
            Self::Development => "development",
            Self::Unknown => UNKNOWN,
        }
    }
}

/// The desktop, named from a fixed list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Desktop(&'static str);

impl Desktop {
    const KNOWN: &[(&str, &str)] = &[
        ("gnome", "gnome"),
        ("kde", "kde"),
        ("xfce", "xfce"),
        ("cinnamon", "cinnamon"),
        ("mate", "mate"),
        ("lxqt", "lxqt"),
        ("lxde", "lxde"),
        ("budgie", "budgie"),
        ("cosmic", "cosmic"),
        ("pantheon", "pantheon"),
        ("unity", "unity"),
        ("deepin", "deepin"),
        ("hyprland", "hyprland"),
        ("sway", "sway"),
        ("niri", "niri"),
        ("river", "river"),
        ("i3", "i3"),
    ];

    /// Reads `XDG_CURRENT_DESKTOP`, a list such as "ubuntu:GNOME".
    pub fn from_env(value: Option<&str>) -> Self {
        let Some(value) = value.filter(|value| !value.trim().is_empty()) else {
            return Self(UNKNOWN);
        };
        for part in value.split(':') {
            let part = part.trim().to_ascii_lowercase();
            let part = part.strip_prefix("x-").unwrap_or(&part);
            if let Some((_, name)) = Self::KNOWN.iter().find(|(key, _)| part.contains(key)) {
                return Self(name);
            }
        }
        Self("other")
    }

    pub fn name(self) -> &'static str {
        self.0
    }
}

/// Whether the desktop session is Wayland or X11.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayServer {
    Wayland,
    X11,
    Unknown,
}

impl DisplayServer {
    /// Reads `XDG_SESSION_TYPE`, and failing that whether `WAYLAND_DISPLAY` or `DISPLAY` is set.
    pub fn from_env(session_type: Option<&str>, wayland: bool, x11: bool) -> Self {
        match session_type.map(str::trim) {
            Some("wayland") => Self::Wayland,
            Some("x11") => Self::X11,
            _ if wayland => Self::Wayland,
            _ if x11 => Self::X11,
            _ => Self::Unknown,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Wayland => "wayland",
            Self::X11 => "x11",
            Self::Unknown => UNKNOWN,
        }
    }
}

/// The operating system's `ID` and `VERSION_ID` from the text of `/etc/os-release`.
pub fn os_release(text: &str) -> (Option<SystemWord>, Option<Version>) {
    let field = |name: &str| {
        text.lines()
            .filter_map(|line| line.split_once('='))
            .find(|(key, _)| key.trim() == name)
            .map(|(_, value)| value.trim().trim_matches('"'))
    };
    (
        field("ID").and_then(SystemWord::parse),
        field("VERSION_ID").and_then(Version::parse),
    )
}

/// What the start event says, and what "Copy details" repeats.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartFacts {
    pub version: Option<Version>,
    pub install: Install,
    pub os: Option<SystemWord>,
    pub os_version: Option<Version>,
    pub desktop: Desktop,
    pub display: DisplayServer,
    pub webkit: Option<Version>,
    pub schema: i64,
}

impl StartFacts {
    /// Each fact as a name and a value.
    pub fn pairs(&self) -> [(&'static str, String); 8] {
        let or_unknown = |text: Option<&str>| text.unwrap_or(UNKNOWN).to_owned();
        [
            (
                "version",
                or_unknown(self.version.as_ref().map(Version::as_str)),
            ),
            ("install", self.install.name().to_owned()),
            ("os", or_unknown(self.os.as_ref().map(SystemWord::as_str))),
            (
                "os_version",
                or_unknown(self.os_version.as_ref().map(Version::as_str)),
            ),
            ("desktop", self.desktop.name().to_owned()),
            ("display", self.display.name().to_owned()),
            (
                "webkit",
                or_unknown(self.webkit.as_ref().map(Version::as_str)),
            ),
            ("schema", self.schema.to_string()),
        ]
    }
}

// Addresses

/// Where a backend is, without saying where: its scheme, its port, and how far away it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    scheme: &'static str,
    port: Option<u16>,
    reach: Reach,
}

/// How far away a host is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    ThisComputer,
    PrivateNetwork,
    Public,
    Unknown,
}

impl Reach {
    fn name(self) -> &'static str {
        match self {
            Self::ThisComputer => "this computer",
            Self::PrivateNetwork => "private network",
            Self::Public => "public",
            Self::Unknown => UNKNOWN,
        }
    }
}

impl Endpoint {
    pub fn of(address: &str) -> Self {
        let unknown = Self {
            scheme: UNKNOWN,
            port: None,
            reach: Reach::Unknown,
        };
        let Ok(url) = Url::parse(address.trim()) else {
            return unknown;
        };
        let scheme = match url.scheme() {
            "http" => "http",
            "https" => "https",
            _ => return unknown,
        };
        let reach = match url.host_str() {
            Some(host) => match host.trim_matches(['[', ']']).parse::<IpAddr>() {
                Ok(ip) => ip_reach(ip),
                Err(_) => domain_reach(host),
            },
            None => Reach::Unknown,
        };
        Self {
            scheme,
            port: url.port_or_known_default(),
            reach,
        }
    }
}

fn domain_reach(name: &str) -> Reach {
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    if name == "localhost" || name.ends_with(".localhost") {
        return Reach::ThisComputer;
    }
    const LOCAL: &[&str] = &[
        ".local",
        ".lan",
        ".home",
        ".internal",
        ".home.arpa",
        ".localdomain",
        ".intranet",
        ".corp",
        ".ts.net",
    ];
    // A name with no dot only resolves on the local network.
    if !name.contains('.') || LOCAL.iter().any(|suffix| name.ends_with(suffix)) {
        return Reach::PrivateNetwork;
    }
    Reach::Public
}

fn ip_reach(ip: IpAddr) -> Reach {
    match ip {
        IpAddr::V4(ip) => v4_reach(ip),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(v4) => v4_reach(v4),
            None => v6_reach(ip),
        },
    }
}

fn v4_reach(ip: Ipv4Addr) -> Reach {
    let [a, b, ..] = ip.octets();
    if ip.is_loopback() || ip.is_unspecified() {
        Reach::ThisComputer
    } else if ip.is_private() || ip.is_link_local() || (a == 100 && (64..128).contains(&b)) {
        Reach::PrivateNetwork
    } else {
        Reach::Public
    }
}

fn v6_reach(ip: Ipv6Addr) -> Reach {
    let first = ip.segments()[0];
    if ip.is_loopback() || ip.is_unspecified() {
        Reach::ThisComputer
    } else if (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80 {
        Reach::PrivateNetwork
    } else {
        Reach::Public
    }
}

// Failures

/// Mosspit's own name for what went wrong, never the server's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Unreachable,
    Unauthorized,
    Status,
    Dropped,
    Stalled,
    Unreadable,
    NotABackend,
    Unsupported,
    RunGone,
    Refused,
    /// The backend ended the turn with an error of its own.
    Reported,
    NoReply,
    /// Mosspit closed while the turn was running, and the turn couldn't be followed again.
    CutShort,
    Storage,
    KeyStore,
    TimedOut,
    Other,
}

impl ErrorKind {
    pub fn of(error: &BackendError) -> Self {
        match error {
            BackendError::Unreachable(_) => Self::Unreachable,
            BackendError::Unauthorized => Self::Unauthorized,
            BackendError::Status { .. } => Self::Status,
            BackendError::Dropped => Self::Dropped,
            BackendError::TimedOut => Self::TimedOut,
            BackendError::Stalled => Self::Stalled,
            BackendError::Protocol(_) => Self::Unreadable,
            BackendError::NotABackend => Self::NotABackend,
            BackendError::Unsupported(_) => Self::Unsupported,
            BackendError::UnknownTurn => Self::RunGone,
            BackendError::InvalidRequest(_) => Self::Refused,
        }
    }

    pub fn of_engine(error: &EngineError) -> Self {
        match error {
            EngineError::Backend(error) => Self::of(error),
            EngineError::Store(_) => Self::Storage,
            EngineError::Keys(_) => Self::KeyStore,
            EngineError::Rejected(_) => Self::Unauthorized,
            EngineError::TimedOut => Self::TimedOut,
            EngineError::Unreadable => Self::Unreadable,
            EngineError::Failed(_) => Self::Reported,
            EngineError::Invalid(_) | EngineError::Busy | EngineError::Occupied(_) => Self::Refused,
            EngineError::NotFound(_) | EngineError::Cancelled => Self::Other,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Unreachable => "unreachable",
            Self::Unauthorized => "unauthorized",
            Self::Status => "status",
            Self::Dropped => "dropped",
            Self::Stalled => "stalled",
            Self::Unreadable => "unreadable",
            Self::NotABackend => "not_a_backend",
            Self::Unsupported => "unsupported",
            Self::RunGone => "run_gone",
            Self::Refused => "refused",
            Self::Reported => "reported_by_backend",
            Self::NoReply => "no_reply",
            Self::CutShort => "cut_short",
            Self::Storage => "storage",
            Self::KeyStore => "key_store",
            Self::TimedOut => "timed_out",
            Self::Other => "other",
        }
    }
}

/// A failure: its kind, and the HTTP status when there was one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure {
    pub kind: ErrorKind,
    pub status: Option<u16>,
}

impl Failure {
    pub fn of(error: &BackendError) -> Self {
        Self {
            kind: ErrorKind::of(error),
            status: status_of(error),
        }
    }

    pub fn of_engine(error: &EngineError) -> Self {
        let status = match error {
            EngineError::Backend(error) => status_of(error),
            _ => None,
        };
        Self {
            kind: ErrorKind::of_engine(error),
            status,
        }
    }

    pub fn kind(kind: ErrorKind) -> Self {
        Self { kind, status: None }
    }
}

fn status_of(error: &BackendError) -> Option<u16> {
    match error {
        BackendError::Status { code, .. } => Some(*code),
        _ => None,
    }
}

// The events

mod area {
    pub const APP: &str = "mosspit::app";
    pub const DATABASE: &str = "mosspit::database";
    pub const BACKEND: &str = "mosspit::backend";
    pub const TURN: &str = "mosspit::turn";
    pub const RECOVERY: &str = "mosspit::recovery";
    pub const SCHEDULER: &str = "mosspit::scheduler";
    pub const UPDATES: &str = "mosspit::updates";
    pub const NOTIFICATIONS: &str = "mosspit::notifications";
    pub const PANIC: &str = "mosspit::panic";
    pub const WINDOW: &str = "mosspit::window";
}

/// Mosspit started.
pub fn started(facts: &StartFacts) {
    let [
        version,
        install,
        os,
        os_version,
        desktop,
        session,
        webkit,
        schema,
    ] = facts.pairs().map(|(_, value)| value);
    info!(
        target: area::APP,
        version = version.as_str(),
        install = install.as_str(),
        os = os.as_str(),
        os_version = os_version.as_str(),
        desktop = desktop.as_str(),
        display = session.as_str(),
        webkit = webkit.as_str(),
        schema = schema.as_str(),
        "started"
    );
}

/// Mosspit is ending normally.
pub fn stopped() {
    info!(target: area::APP, "stopped");
}

/// The database was brought from one schema version to another.
pub fn database_migrated(from: i64, to: i64) {
    info!(target: area::DATABASE, from, to, "migrated");
}

/// A copy of the database was written before an upgrade from `from`.
pub fn database_backed_up(from: i64) {
    info!(target: area::DATABASE, from, "backed_up");
}

/// The database's copy before an upgrade couldn't be written, so the upgrade didn't happen.
pub fn database_backup_failed(from: i64) {
    error!(target: area::DATABASE, from, "backup_failed");
}

/// The database was made by a newer Mosspit, and was left untouched.
pub fn database_too_new(found: i64, known: i64) {
    error!(target: area::DATABASE, found, known, "too_new");
}

pub fn backend_added(id: &BackendId, kind: BackendKind, at: Endpoint) {
    info!(
        target: area::BACKEND,
        backend = safe_id(id.as_str()),
        kind = kind_name(kind),
        scheme = at.scheme,
        port = at.port,
        reach = at.reach.name(),
        "added"
    );
}

/// A backend was changed. `at` is its new address when that changed, and `key` says what
/// happened to its key: "kept", "replaced" or "removed".
pub fn backend_changed(id: &BackendId, kind: BackendKind, at: Option<Endpoint>, key: &'static str) {
    let at = at.as_ref();
    info!(
        target: area::BACKEND,
        backend = safe_id(id.as_str()),
        kind = kind_name(kind),
        scheme = at.map(|at| at.scheme),
        port = at.and_then(|at| at.port),
        reach = at.map(|at| at.reach.name()),
        key,
        "changed"
    );
}

pub fn backend_removed(id: &BackendId, kind: BackendKind) {
    info!(
        target: area::BACKEND,
        backend = safe_id(id.as_str()),
        kind = kind_name(kind),
        "removed"
    );
}

/// A backend's address and key were tried. `version` is what a Hermes server reports.
pub fn backend_tested(kind: BackendKind, at: Endpoint, outcome: Result<Option<&Version>, Failure>) {
    match outcome {
        Ok(version) => info!(
            target: area::BACKEND,
            kind = kind_name(kind),
            scheme = at.scheme,
            port = at.port,
            reach = at.reach.name(),
            outcome = "passed",
            server_version = version.map(Version::as_str),
            "tested"
        ),
        Err(failure) => warn!(
            target: area::BACKEND,
            kind = kind_name(kind),
            scheme = at.scheme,
            port = at.port,
            reach = at.reach.name(),
            outcome = "failed",
            error = failure.kind.name(),
            status = failure.status,
            "tested"
        ),
    }
}

/// A turn ended stuck.
pub fn turn_stuck(session: &SessionId, backend: BackendKind, failure: Failure) {
    warn!(
        target: area::TURN,
        session = safe_id(session.as_str()),
        backend = kind_name(backend),
        error = failure.kind.name(),
        status = failure.status,
        "stuck"
    );
}

/// What became of Codex's app server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodexServer {
    Started,
    /// Mosspit stopped it.
    Stopped,
    /// It ended without being asked to.
    Died,
}

/// Codex's app server started, stopped or died. `version` is Codex's own, when known.
pub fn codex_server(event: CodexServer, version: Option<&Version>) {
    let version = version.map(Version::as_str);
    match event {
        CodexServer::Started => {
            info!(target: area::BACKEND, kind = "codex", codex_version = version, "app_server_started");
        }
        CodexServer::Stopped => info!(target: area::BACKEND, kind = "codex", "app_server_stopped"),
        CodexServer::Died => warn!(target: area::BACKEND, kind = "codex", "app_server_died"),
    }
}

/// What became of an agent's program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentServer {
    Started,
    /// Mosspit stopped it.
    Stopped,
    /// Mosspit ended it because a stopped turn didn't end.
    Ended,
    /// It ended without being asked to.
    Died,
}

/// An agent's program started, stopped or died. `agent` is the named agent's id from the
/// fixed list, or "other", and `version` the agent's own, when known.
pub fn acp_server(event: AgentServer, agent: &'static str, version: Option<&Version>) {
    let version = version.map(Version::as_str);
    match event {
        AgentServer::Started => {
            info!(target: area::BACKEND, kind = "acp", agent, agent_version = version, "agent_started");
        }
        AgentServer::Stopped => info!(target: area::BACKEND, kind = "acp", agent, "agent_stopped"),
        AgentServer::Ended => {
            warn!(target: area::BACKEND, kind = "acp", agent, "agent_ended_after_stop")
        }
        AgentServer::Died => warn!(target: area::BACKEND, kind = "acp", agent, "agent_died"),
    }
}

/// What Mosspit found of an agent: whether it is on this computer and whether it is signed in.
pub fn acp_checked(agent: &'static str, found: bool, signed_in: Option<bool>) {
    info!(target: area::BACKEND, kind = "acp", agent, found, signed_in, "checked");
}

/// What Mosspit found of Codex: whether it is on this computer, its version, whether it is
/// signed in to ChatGPT and the plan, a word from a fixed list.
pub fn codex_checked(
    found: bool,
    version: Option<&Version>,
    signed_in: Option<bool>,
    plan: Option<&'static str>,
) {
    info!(
        target: area::BACKEND,
        kind = "codex",
        found,
        codex_version = version.map(Version::as_str),
        signed_in,
        plan,
        "checked"
    );
}

/// What Mosspit found of Claude Code: whether it is on this computer, its version, whether it
/// is signed in, and the plan, a word from a fixed list or "per_token".
pub fn claude_checked(
    found: bool,
    version: Option<&Version>,
    signed_in: Option<bool>,
    plan: Option<&'static str>,
) {
    info!(
        target: area::BACKEND,
        kind = "claude_code",
        found,
        claude_code_version = version.map(Version::as_str),
        signed_in,
        plan,
        "checked"
    );
}

/// After a restart, how many running turns were followed again and how many were cut short.
pub fn recovered(picked_up: usize, cut_short: usize) {
    info!(
        target: area::RECOVERY,
        picked_up,
        cut_short,
        "recovered"
    );
}

/// How a schedule's run came to start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunStart {
    OnTime,
    Late,
    ByHand,
}

pub fn run_started(schedule: &ScheduleId, start: RunStart) {
    let id = safe_id(schedule.as_str());
    match start {
        RunStart::OnTime => info!(target: area::SCHEDULER, schedule = id, "run_started"),
        RunStart::Late => info!(target: area::SCHEDULER, schedule = id, "run_started_late"),
        RunStart::ByHand => info!(target: area::SCHEDULER, schedule = id, "run_started_by_hand"),
    }
}

/// A run was skipped because the schedule's last run was still going.
pub fn run_skipped(schedule: &ScheduleId) {
    info!(target: area::SCHEDULER, schedule = safe_id(schedule.as_str()), "run_skipped");
}

/// A run's time went by while Mosspit wasn't running, and the schedule skips late runs.
pub fn run_missed(schedule: &ScheduleId) {
    info!(target: area::SCHEDULER, schedule = safe_id(schedule.as_str()), "run_missed");
}

/// A schedule paused itself after its runs ended stuck `failures` times in a row.
pub fn schedule_paused(schedule: &ScheduleId, failures: u32) {
    warn!(
        target: area::SCHEDULER,
        schedule = safe_id(schedule.as_str()),
        failures,
        "paused_itself"
    );
}

/// What happened to an update. The window reports these, since it runs the updater.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum UpdateNote {
    /// A check found nothing newer.
    Current,
    /// A check found a newer version.
    Available {
        version: String,
    },
    CheckFailed,
    Downloaded {
        version: String,
    },
    DownloadFailed {
        version: String,
    },
    Installing {
        version: String,
    },
    InstallFailed {
        version: String,
    },
    /// The package's signature didn't match, so it was refused.
    Refused {
        version: String,
    },
}

pub fn update(note: &UpdateNote) {
    let version = |text: &str| Version::parse(text).map(|version| version.0);
    match note {
        UpdateNote::Current => info!(target: area::UPDATES, outcome = "current", "checked"),
        UpdateNote::Available { version: found } => info!(
            target: area::UPDATES,
            outcome = "available",
            version = version(found),
            "checked"
        ),
        UpdateNote::CheckFailed => warn!(target: area::UPDATES, outcome = "failed", "checked"),
        UpdateNote::Downloaded { version: found } => {
            info!(target: area::UPDATES, version = version(found), "downloaded")
        }
        UpdateNote::DownloadFailed { version: found } => {
            warn!(target: area::UPDATES, version = version(found), "download_failed")
        }
        UpdateNote::Installing { version: found } => {
            info!(target: area::UPDATES, version = version(found), "installing")
        }
        UpdateNote::InstallFailed { version: found } => {
            warn!(target: area::UPDATES, version = version(found), "install_failed")
        }
        UpdateNote::Refused { version: found } => {
            warn!(target: area::UPDATES, version = version(found), "refused")
        }
    }
}

/// Which notification couldn't be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationKind {
    Bot(NoticeKind),
    Test,
    /// A note from the app itself, about no bot.
    App,
}

pub fn notification_not_sent(what: NotificationKind, supported: bool) {
    let what = match what {
        NotificationKind::Bot(NoticeKind::NeedsYou) => "needs_you",
        NotificationKind::Bot(NoticeKind::Finished) => "finished",
        NotificationKind::Bot(NoticeKind::Stuck) => "stuck",
        NotificationKind::Test => "test",
        NotificationKind::App => "app",
    };
    let why = if supported {
        "desktop_refused"
    } else {
        "unsupported"
    };
    warn!(target: area::NOTIFICATIONS, what, why, "not_sent");
}

/// A panic, with its message and where it happened. A message the code wrote whole is kept.
/// One built at run time could hold anything, so only the standard library's own wording of
/// it is kept.
pub fn panicked(info: &PanicHookInfo<'_>) {
    const STANDARD: &[&str] = &[
        "called `Option::unwrap()` on a `None` value",
        "called `Result::unwrap()` on an `Err` value",
        "called `Result::unwrap_err()` on an `Ok` value",
        "index out of bounds",
        "attempt to add with overflow",
        "attempt to subtract with overflow",
        "attempt to multiply with overflow",
        "attempt to divide by zero",
        "already borrowed",
        "already mutably borrowed",
        "byte index",
        "range end index",
        "range start index",
    ];
    let payload = info.payload();
    let message = if let Some(text) = payload.downcast_ref::<&'static str>() {
        cut(text, WINDOW_ERROR_LENGTH)
    } else if let Some(text) = payload.downcast_ref::<String>() {
        STANDARD
            .iter()
            .find(|head| text.starts_with(*head))
            .map_or("a message built at run time", |head| *head)
            .to_owned()
    } else {
        String::new()
    };
    let at = info
        .location()
        .map(|location| {
            format!(
                "{}:{}:{}",
                short_source(location.file()),
                location.line(),
                location.column()
            )
        })
        .unwrap_or_else(|| UNKNOWN.to_owned());
    error!(
        target: area::PANIC,
        text = message.as_str(),
        at = at.as_str(),
        "panicked"
    );
}

/// The last three parts of a source path, enough to find the file without naming a folder.
fn short_source(file: &str) -> String {
    let parts: Vec<&str> = file.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    parts[parts.len().saturating_sub(3)..].join("/")
}

/// An error in the window that nothing caught, cleaned and cut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowError {
    message: String,
    at: String,
}

impl WindowError {
    /// `source` is the script's address, kept only as a path when it is one of the app's own.
    pub fn new(message: &str, source: &str, line: u32, column: u32) -> Self {
        Self {
            message: clean(message, WINDOW_ERROR_LENGTH),
            at: format!("{}:{line}:{column}", script_path(source)),
        }
    }
}

pub fn window_error(error: &WindowError) {
    error!(
        target: area::WINDOW,
        text = error.message.as_str(),
        at = error.at.as_str(),
        "uncaught"
    );
}

/// The path of one of the app's own scripts, or a word saying where it was instead.
fn script_path(source: &str) -> String {
    let source = source.trim();
    if source.is_empty() {
        return UNKNOWN.to_owned();
    }
    let Ok(url) = Url::parse(source) else {
        return "elsewhere".to_owned();
    };
    let app_host = matches!(
        url.host_str(),
        Some("localhost" | "tauri.localhost" | "127.0.0.1")
    );
    if !(url.scheme() == "tauri" || app_host) {
        return "elsewhere".to_owned();
    }
    let path = url.path();
    let plain = path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_'));
    if plain && path.len() <= 120 {
        path.to_owned()
    } else {
        "app".to_owned()
    }
}

/// Free text kept only in words from a fixed list of the wording errors use. Every other
/// word, and anything in quotes, becomes an ellipsis, so nothing a person, a model or a
/// server wrote can pass. Then cut to `max` characters.
pub fn clean(text: &str, max: usize) -> String {
    let unquoted = without_quotes(text);
    let mut words: Vec<&str> = Vec::new();
    for token in unquoted.split_whitespace() {
        let word = if known(token) { token } else { HIDDEN };
        if !(word == HIDDEN && words.last() == Some(&HIDDEN)) {
            words.push(word);
        }
    }
    cut(&words.join(" "), max)
}

fn without_quotes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut closing: Option<char> = None;
    let mut previous = ' ';
    for c in text.chars() {
        match closing {
            Some(close) => {
                if c == close {
                    closing = None;
                    out.push_str(HIDDEN);
                }
            }
            None => {
                // An apostrophe inside a word, as in "can't", is not a quote.
                let opens = match c {
                    '"' | '`' => Some(c),
                    '\'' if !previous.is_alphanumeric() => Some('\''),
                    '“' => Some('”'),
                    '‘' => Some('’'),
                    '«' => Some('»'),
                    _ => None,
                };
                match opens {
                    Some(close) => closing = Some(close),
                    None => out.push(c),
                }
            }
        }
        previous = c;
    }
    if closing.is_some() {
        out.push_str(HIDDEN);
    }
    out
}

/// Whether a word is one of the fixed list, or a short number.
fn known(token: &str) -> bool {
    let bare = token.trim_matches(|c: char| "()[]{},.:;!?".contains(c));
    if bare.is_empty() {
        return token.len() <= 3;
    }
    if bare.len() <= 3 && bare.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    let lower = bare.to_lowercase().replace('’', "'");
    VOCABULARY.contains(&lower.as_str())
}

/// The words an error in the window may keep: the names of errors and the engine's wording.
const VOCABULARY: &[&str] = &[
    "error",
    "typeerror",
    "referenceerror",
    "syntaxerror",
    "rangeerror",
    "urierror",
    "evalerror",
    "aggregateerror",
    "internalerror",
    "domexception",
    "securityerror",
    "notallowederror",
    "aborterror",
    "networkerror",
    "quotaexceedederror",
    "invalidstateerror",
    "notfounderror",
    "notsupportederror",
    "datacloneerror",
    "unhandled",
    "promise",
    "rejection",
    "uncaught",
    "undefined",
    "null",
    "nan",
    "is",
    "isn't",
    "not",
    "a",
    "an",
    "the",
    "of",
    "to",
    "in",
    "at",
    "on",
    "for",
    "from",
    "with",
    "by",
    "be",
    "been",
    "has",
    "have",
    "was",
    "were",
    "are",
    "and",
    "or",
    "no",
    "object",
    "function",
    "constructor",
    "class",
    "evaluating",
    "can't",
    "cannot",
    "could",
    "couldn't",
    "find",
    "found",
    "variable",
    "property",
    "properties",
    "read",
    "reading",
    "set",
    "setting",
    "get",
    "getting",
    "access",
    "accessing",
    "before",
    "after",
    "initialization",
    "initialized",
    "maximum",
    "call",
    "stack",
    "size",
    "exceeded",
    "invalid",
    "array",
    "length",
    "json",
    "unexpected",
    "token",
    "end",
    "input",
    "character",
    "string",
    "number",
    "boolean",
    "symbol",
    "bigint",
    "iterable",
    "defined",
    "assign",
    "assignment",
    "readonly",
    "read-only",
    "const",
    "constant",
    "import",
    "importing",
    "module",
    "script",
    "load",
    "loading",
    "failed",
    "fetch",
    "network",
    "connection",
    "lost",
    "timed",
    "out",
    "timeout",
    "memory",
    "value",
    "values",
    "type",
    "argument",
    "arguments",
    "parameter",
    "expected",
    "got",
    "received",
    "missing",
    "unknown",
    "illegal",
    "invocation",
    "permission",
    "denied",
    "allowed",
    "operation",
    "aborted",
    "abort",
    "request",
    "response",
    "resource",
    "parse",
    "convert",
    "element",
    "node",
    "child",
    "document",
    "window",
    "event",
    "listener",
    "handler",
    "callback",
    "method",
    "index",
    "range",
    "bounds",
    "negative",
    "too",
    "large",
    "many",
    "recursion",
    "infinite",
    "loop",
    "state",
    "effect",
    "component",
    "mount",
    "unmount",
    "svelte",
    "tauri",
    "ipc",
    "invoke",
    "command",
    "plugin",
    "channel",
    "already",
    "closed",
    "used",
    "while",
    "during",
    "does",
    "did",
    "doesn't",
    "exist",
    "exists",
    "empty",
    "non-object",
    "zero",
    "divide",
    "division",
    "precision",
    "radix",
    "digits",
    "format",
    "date",
    "time",
    "url",
    "protocol",
    "origin",
    "blocked",
    "policy",
    "content",
    "security",
    "quota",
    "storage",
    "clipboard",
    "unsupported",
    "supported",
    "implemented",
    "available",
    "unavailable",
    "internal",
    "unreachable",
    "code",
    "reached",
    "should",
    "never",
    "happen",
    "this",
    "that",
    "it",
    "its",
    "only",
    "must",
    "can",
    "may",
];

fn cut(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut short: String = text.chars().take(max.saturating_sub(1)).collect();
    short.push_str(HIDDEN);
    short
}

/// An id as written, when it is one of Mosspit's own plain ids.
fn safe_id(id: &str) -> &str {
    let plain = id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if plain && !id.is_empty() && id.len() <= 64 {
        id
    } else {
        "unreadable"
    }
}

fn kind_name(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::Hermes => "hermes",
        BackendKind::OpenAi => "openai",
        BackendKind::Codex => "codex",
        BackendKind::ClaudeCode => "claude_code",
        BackendKind::Acp => "acp",
    }
}

// Writing the events as lines

/// Whether an event belongs in the log: Mosspit's own, at info level or above.
pub fn wanted(metadata: &Metadata<'_>) -> bool {
    metadata.target().starts_with(TARGET_PREFIX) && *metadata.level() <= Level::INFO
}

/// Turns Mosspit's events into lines and hands each to `write`. Spans are ignored.
pub struct LineSubscriber<W> {
    write: W,
}

impl<W: Fn(&str) + Send + Sync + 'static> LineSubscriber<W> {
    pub fn new(write: W) -> Self {
        Self { write }
    }
}

impl<W: Fn(&str) + Send + Sync + 'static> Subscriber for LineSubscriber<W> {
    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        if self.enabled(metadata) {
            Interest::always()
        } else {
            Interest::never()
        }
    }

    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.is_event() && wanted(metadata)
    }

    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::INFO)
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}

    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        if !self.enabled(event.metadata()) {
            return;
        }
        let line = format_line(&jiff::Timestamp::now(), event);
        (self.write)(&line);
    }

    fn enter(&self, _: &Id) {}

    fn exit(&self, _: &Id) {}
}

/// One event as a line: the UTC time, the level, the area, the event and its facts.
pub fn format_line(at: &jiff::Timestamp, event: &Event<'_>) -> String {
    let metadata = event.metadata();
    let area = metadata
        .target()
        .strip_prefix(TARGET_PREFIX)
        .unwrap_or("other");
    let mut fields = Fields::default();
    event.record(&mut fields);
    let mut line = format!(
        "{} {:<5} {area} {}",
        at.strftime("%Y-%m-%dT%H:%M:%S%.3fZ"),
        metadata.level(),
        fields.message
    );
    for (name, value) in &fields.pairs {
        let _ = write!(line, " {name}={value}");
    }
    line
}

/// An event's fields, each value quoted when it holds a space or anything unusual.
#[derive(Default)]
pub struct Fields {
    pub message: String,
    pub pairs: Vec<(&'static str, String)>,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.put(field, value.to_owned());
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.put(field, format!("{value:?}"));
    }
}

impl Fields {
    fn put(&mut self, field: &Field, value: String) {
        if field.name() == "message" {
            self.message = value;
            return;
        }
        let plain = !value.is_empty()
            && value.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+' | ':' | '/')
            });
        let value = if plain { value } else { format!("{value:?}") };
        self.pairs.push((field.name(), value));
    }
}

/// Keeps a second subscriber registered for the life of the process. With only one, tracing
/// asks just the thread that reaches an event first whether anyone wants it, so a subscriber
/// set on another thread can miss that event for good. Tests that listen on one thread call this.
pub fn ask_every_subscriber() {
    static KEPT: std::sync::OnceLock<tracing::Dispatch> = std::sync::OnceLock::new();
    KEPT.get_or_init(|| tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()));
}

#[cfg(any(test, feature = "testkit"))]
pub mod capture {
    //! Collects events in a test, instead of writing them anywhere.

    use std::sync::{Arc, Mutex, PoisonError};

    use super::*;

    /// One event: its area, its name, and its facts as written.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Captured {
        pub area: String,
        pub event: String,
        pub fields: Vec<(String, String)>,
    }

    impl Captured {
        pub fn field(&self, name: &str) -> Option<&str> {
            self.fields
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        }
    }

    #[derive(Clone, Default)]
    pub struct Events(Arc<Mutex<Vec<Captured>>>);

    impl Events {
        pub fn all(&self) -> Vec<Captured> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }

        /// The events of one area with one name.
        pub fn named(&self, area: &str, event: &str) -> Vec<Captured> {
            self.all()
                .into_iter()
                .filter(|captured| captured.area == area && captured.event == event)
                .collect()
        }
    }

    struct Capture(Events);

    impl Subscriber for Capture {
        fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
            Interest::sometimes()
        }

        fn enabled(&self, metadata: &Metadata<'_>) -> bool {
            metadata.is_event() && wanted(metadata)
        }

        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }

        fn record(&self, _: &Id, _: &Record<'_>) {}

        fn record_follows_from(&self, _: &Id, _: &Id) {}

        fn event(&self, event: &Event<'_>) {
            if !self.enabled(event.metadata()) {
                return;
            }
            let mut fields = Fields::default();
            event.record(&mut fields);
            let area = event
                .metadata()
                .target()
                .strip_prefix(TARGET_PREFIX)
                .unwrap_or_default()
                .to_owned();
            let captured = Captured {
                area,
                event: fields.message,
                fields: fields
                    .pairs
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), value))
                    .collect(),
            };
            (self.0)
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(captured);
        }

        fn enter(&self, _: &Id) {}

        fn exit(&self, _: &Id) {}
    }

    /// Captures this thread's events until the guard is dropped.
    pub fn start() -> (Events, tracing::subscriber::DefaultGuard) {
        ask_every_subscriber();
        let events = Events::default();
        let guard = tracing::subscriber::set_default(Capture(events.clone()));
        (events, guard)
    }
}

#[cfg(test)]
mod tests;
