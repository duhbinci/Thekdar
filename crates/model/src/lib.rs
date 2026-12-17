//! Wire types shared by the Thekdar server and the WASM web UI.

use serde::{Deserialize, Serialize};

/// One Claude Code session and the agents it spawned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Orchestrator {
    pub id: String,
    pub cwd: Option<String>,
    pub title: String,
    pub started_ms: Option<i64>,
    /// When the transcript last changed; a session is "active" if this is recent.
    pub modified_ms: i64,
    /// The orchestrator's own thread: what the user asked, what Claude said and did.
    pub events: Vec<Event>,
    /// Files written during the session, by Claude or by its agents; newest version of each.
    pub artifacts: Vec<Artifact>,
    /// Name of the tmux session running this Claude session, when Thekdar started one.
    #[serde(default)]
    pub tmux: Option<String>,
    /// Model and effort of the latest reply, or what they were switched to since.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    /// When the latest reply was written.
    #[serde(default)]
    pub replied_ms: Option<i64>,
    pub agents: Vec<Agent>,
}

/// A worker session (OpenCode, reached directly or through Paseo).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    /// Stable key within the orchestrator.
    pub key: String,
    /// Key of the agent that started this one; `None` means the Claude orchestrator did.
    pub parent: Option<String>,
    pub title: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub opencode_session: Option<String>,
    pub paseo_agent: Option<String>,
    pub status: Status,
    pub created_ms: Option<i64>,
    pub updated_ms: Option<i64>,
    pub tokens: Tokens,
    pub events: Vec<Event>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Running,
    Done,
    Failed,
    /// Launched by the orchestrator but no matching OpenCode session was found.
    Unlinked,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub at_ms: Option<i64>,
    pub who: Who,
    pub kind: Kind,
    /// Short label, e.g. a tool name.
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Who {
    /// The human at the keyboard.
    User,
    /// The Claude orchestrator.
    Claude,
    /// The worker agent.
    Agent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// Instruction or follow-up sent to the agent.
    Instruction,
    Reasoning,
    Reply,
    ToolCall,
    /// The provider or runtime reported a failure (auth, quota, crash).
    Error,
}

/// Entry in the "recent Claude sessions" picker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    pub project: String,
    pub title: String,
    pub modified_ms: i64,
    pub agent_calls: u32,
    /// True while a Thekdar-managed tmux session is running this Claude session.
    #[serde(default)]
    pub running: bool,
}

/// Body of `POST /api/agents/send`: a follow-up message for a worker session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SendRequest {
    pub opencode_session: String,
    pub text: String,
    /// Run this follow-up with a different OpenCode model (`provider/model`).
    #[serde(default)]
    pub model: Option<String>,
}

/// Body of `POST /api/sessions/{id}/message`: a message for the Claude orchestrator's main thread.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SendMessage {
    pub text: String,
    /// Interrupt whatever Claude is doing first (Esc), then send.
    #[serde(default)]
    pub interrupt: bool,
}

/// A slash command offered in the composer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandInfo {
    pub name: String,
    pub description: String,
    /// False for Claude Code built-ins that only work when typed in its terminal.
    pub runnable: bool,
}

/// A file produced during a session, shown in the artifacts panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Artifact {
    pub path: String,
    pub kind: ArtifactKind,
    pub content: String,
    pub at_ms: Option<i64>,
    /// Title of the agent that wrote it; `None` means Claude itself.
    pub by: Option<String>,
    /// True when the content was cut to keep the response small.
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArtifactKind {
    Markdown,
    Html,
    Svg,
    Code,
    Text,
}

/// Body of `POST /api/chats`: start a new Claude Code session in tmux.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewChat {
    pub cwd: String,
    pub model: Option<String>,
    pub permission_mode: Option<String>,
    pub effort: Option<String>,
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewChatReply {
    pub id: String,
}

/// Body of `POST /api/sessions/{id}/open`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenRequest {
    /// Open even though the session looks active in another terminal.
    pub force: bool,
}

/// Body of `POST /api/sessions/{id}/model`: switch a running session's model and/or effort.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SwitchModel {
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// Body of `POST /api/sessions/{id}/keys`: named keys for a prompt Claude is waiting on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Keys {
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Screen {
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DirListing {
    pub path: String,
    pub parent: Option<String>,
    pub dirs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelList {
    pub claude: Vec<ModelInfo>,
    pub opencode: Vec<String>,
}

/// Token counts for some span of use. Counts are tokens, not dollars.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenTotals {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub requests: u64,
    /// Only set when the provider reports a cost.
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelUsage {
    pub model: String,
    pub totals: TokenTotals,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DayUsage {
    pub date: String,
    /// Input + output + reasoning tokens, so cache reads do not drown the chart.
    pub tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderUsage {
    pub name: String,
    pub available: bool,
    pub note: Option<String>,
    pub total: TokenTotals,
    pub by_model: Vec<ModelUsage>,
    pub by_day: Vec<DayUsage>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub days: u32,
    pub generated_ms: i64,
    pub providers: Vec<ProviderUsage>,
}

/// An Android device visible to adb.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub serial: String,
    /// adb's state: `device`, `unauthorized`, `offline`, `no permissions`, …
    pub state: String,
    pub model: String,
    pub android: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tap {
    pub x: u32,
    pub y: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Swipe {
    pub x1: u32,
    pub y1: u32,
    pub x2: u32,
    pub y2: u32,
    pub ms: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhoneKey {
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhoneText {
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstallApk {
    pub apk: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GrantPermission {
    pub permission: String,
}

/// Text output of an adb action (what it printed, or why it failed).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhoneOutput {
    pub ok: bool,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApkInfo {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub modified_ms: i64,
}
