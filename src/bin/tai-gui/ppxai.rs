//! ppxai's wire format, in one place (ADR 0001 decision 5): the routes
//! tai-gui calls, the JSON it sends and how it reads the answers. Nothing
//! else in tai builds a ppxai request or parses a ppxai body.
//!
//! Every call names one engine slot in `X-Session-Id` (ppxai
//! `server/state.py`). The slot holds the active conversation, so chat
//! calls and the runs started from them must name the same slot: ppxai
//! stamps a run's `session_id` with that slot's conversation, and merges a
//! run's result only into it (ppxai ADR 0018, `f7c6acee`, "feat(agent):
//! runs know their conversation; a result merges once (ADR 0018)").
//!
//! How far each route can be trusted (ppxai `docs/api-gateway.md`):
//! - `/v1/oneshot` is stable.
//! - `/v1/agent/*` isn't sealed. tai relies only on what ppxai's fence
//!   (`tests/test_run_session_contract.py`) pins: `session_id`,
//!   `merged_at`, `?session=`, `?status=`, the two structured 409s of
//!   `/sessions/merge-run-result`, and `GET /status`'s `session_name`, the
//!   slot's conversation. The other fields are read when present.
//! - `GET /providers`, `POST /providers` and `GET /models` are internal
//!   (`docs/api-gateway.md`, "What's not in the gateway tier"), read for
//!   the chat pane's provider and model picker. The contract test covers
//!   them.
//! - `/chat` (SSE), `/interrupt`, `/consent`, `/shell-consent`, `GET` and
//!   `POST /tools`, `GET /commands` and `POST /command/<name>` are internal
//!   and may change with any ppxai release; they're the conversation the
//!   web app has. The command set is ppxai's roster (ppxai ADR 0007), not
//!   a list in tai.
//!   `ChatEvent` reads only the events tai shows, so a new event type
//!   doesn't break a stream. The contract test covers them.
//! - A conversation name is opaque: `session_` and more, unique per
//!   conversation since ppxai `bac85e6e`. `GET /status`'s `session_id` is
//!   the slot, not the conversation.
//!
//! `contract_against_a_live_server` below checks all of it against a real
//! `ppxai-server --owned`.

// The run calls have no caller outside the contract test until tai-gui's
// run views exist (ADR 0011, "Reference: runs spawned from a chat session").
#![cfg_attr(not(test), allow(dead_code))]

use std::{
    io::BufRead,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use serde_json::Value;

use crate::{
    attach::{self, Attachment},
    engine::{Link, random_hex},
};

/// How long a one-shot answer may take. Models can be slow; ppxai's own
/// enrichment path has its own timeout and answers 504 past it.
const ONESHOT_TIMEOUT: Duration = Duration::from_secs(300);
/// How long starting a run or merging its result may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a slash command may take; `/doctor probe` calls providers.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
/// The client id tai-gui gives the roster and commands. ppxai knows only
/// its own clients (`KNOWN_CLIENTS`, `commands/factory.py`) and answers
/// 400 to others; tai-gui follows the web app, so it speaks as it.
const COMMAND_CLIENT: &str = "web";

/// ppxai through one engine slot.
#[derive(Clone)]
pub struct Client {
    link: Link,
}

impl Client {
    /// A client on a new slot of its own. ppxai creates the slot on the
    /// first call that resolves it.
    pub fn new(link: &Link) -> Result<Self, String> {
        let slot = random_hex(8).map_err(|e| format!("no randomness for a slot id: {e}"))?;
        Ok(Self {
            link: link.in_slot(format!("tai-{slot}")),
        })
    }

    /// One prompt, no history: `POST /v1/oneshot`. With no provider or
    /// model, ppxai uses its `default_provider` and that provider's
    /// `default_model`.
    pub fn oneshot(
        &self,
        prompt: &str,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<Answer, String> {
        let mut body = serde_json::json!({ "prompt": prompt });
        if let Some(provider) = provider {
            body["provider"] = provider.into();
        }
        if let Some(model) = model {
            body["model"] = model.into();
        }
        match self.link.post_json("/v1/oneshot", &body, ONESHOT_TIMEOUT)? {
            (200, text) => Answer::parse(&text),
            (status, text) => Err(format!("{status}: {}", detail(&text))),
        }
    }

    /// The providers ppxai has configured, and the slot's current one:
    /// `GET /providers`.
    pub fn providers(&self) -> Result<Providers, String> {
        match self.link.get("/providers")? {
            (200, text) => Providers::parse(&json(&text)?),
            (status, text) => Err(format!("/providers: {status}: {}", detail(&text))),
        }
    }

    /// The models of `provider`. ppxai lists only the slot's current
    /// provider's models, so this makes `provider` the slot's provider
    /// first (`POST /providers`, then `GET /models`). With them, how many
    /// messages the switch cleared from the context, if ppxai says.
    pub fn models(&self, provider: &str) -> Result<(Vec<Model>, Option<u64>), String> {
        let body = serde_json::json!({ "provider": provider });
        let cleared = match self.link.post_json("/providers", &body, CALL_TIMEOUT)? {
            (200, text) => json(&text)?["context_reset"].as_u64().filter(|n| *n > 0),
            (status, text) => return Err(format!("{provider}: {status}: {}", detail(&text))),
        };
        match self.link.get("/models")? {
            (200, text) => Ok((Model::parse_list(&json(&text)?)?, cleared)),
            (status, text) => Err(format!("/models: {status}: {}", detail(&text))),
        }
    }

    /// The name of the slot's active conversation (`session_…`). Also
    /// creates the slot, or recreates it if ppxai expired it.
    pub fn conversation(&self) -> Result<String, String> {
        match self.link.get("/status")? {
            (200, text) => {
                let v = json(&text)?;
                v["session_name"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
                    .ok_or_else(|| format!("/status has no session_name: {text}"))
            }
            (status, text) => Err(format!("/status: {status}: {}", detail(&text))),
        }
    }

    /// Start a tool-free run of `task` (`POST /v1/agent/run`), stamped with
    /// the slot's conversation: its id.
    pub fn start_run(
        &self,
        task: &str,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Result<String, String> {
        // ppxai stamps only from a slot that exists, and never creates one
        // for this; an expired slot would leave the run unstamped.
        self.conversation()?;
        let mut body = serde_json::json!({ "task": task });
        if let Some(provider) = provider {
            body["provider"] = provider.into();
        }
        if let Some(model) = model {
            body["model"] = model.into();
        }
        match self.link.post_json("/v1/agent/run", &body, CALL_TIMEOUT)? {
            (200..=202, text) => json(&text)?["run_id"]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("no run_id in {text}")),
            (status, text) => Err(format!("starting a run: {status}: {}", detail(&text))),
        }
    }

    /// Start a tool-capable run (`POST /v1/agent/task`) from `body`, an
    /// `AgentTaskRequest` (`grammar::TaskArgs::body`), stamped with the
    /// slot's conversation: its id. ppxai's refusals, such as the tier being
    /// off (403) or a missing grant (422), come back as its own words.
    pub fn start_task(&self, body: &Value) -> Result<String, String> {
        self.conversation()?;
        match self.link.post_json("/v1/agent/task", body, CALL_TIMEOUT)? {
            (200..=202, text) => json(&text)?["run_id"]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("no run_id in {text}")),
            (status, text) => Err(format!("{status}: {}", detail(&text))),
        }
    }

    /// The slot's working directory, `GET /context/working_dir`, which a
    /// `/task` run gets unless its line names one.
    /// How full the conversation's context is, `GET /context/info` (the
    /// web app's context badge, `updateContextInfo`).
    pub fn context_info(&self) -> Result<ContextInfo, String> {
        match self.link.get("/context/info")? {
            (200, text) => Ok(ContextInfo::parse(&json(&text)?)),
            (status, text) => Err(format!("/context/info: {status}: {}", detail(&text))),
        }
    }

    /// The session's token totals and estimated cost, `GET /usage`.
    pub fn usage(&self) -> Result<Usage, String> {
        match self.link.get("/usage")? {
            (200, text) => Ok(Usage::parse(&json(&text)?)),
            (status, text) => Err(format!("/usage: {status}: {}", detail(&text))),
        }
    }

    /// Set a tool setting, `POST /tools/config`, as the web app's Verbose
    /// Tools item sets `verbose` to `on` or `off`.
    pub fn set_tool_config(&self, setting: &str, value: &str) -> Result<(), String> {
        let body = serde_json::json!({ "setting": setting, "value": value });
        match self.link.post_json("/tools/config", &body, CALL_TIMEOUT)? {
            (200, _) => Ok(()),
            (status, text) => Err(format!("/tools/config: {status}: {}", detail(&text))),
        }
    }

    /// Turn ppxai's debug log on or off, `POST /debug-log`: whether it's
    /// on now, and its file.
    pub fn set_debug_log(&self, on: bool) -> Result<(bool, Option<String>), String> {
        let body = serde_json::json!({ "enabled": on });
        match self.link.post_json("/debug-log", &body, CALL_TIMEOUT)? {
            (200, text) => {
                let v = json(&text)?;
                Ok((
                    v["enabled"].as_bool().unwrap_or(on),
                    v["log_file"].as_str().map(str::to_string),
                ))
            }
            (status, text) => Err(format!("/debug-log: {status}: {}", detail(&text))),
        }
    }

    /// A file attached to the conversation, by its id, `GET
    /// /files/serve/{id}`, as the web app previews one.
    pub fn attached_file(&self, file_id: &str) -> Result<Vec<u8>, String> {
        let id: String = url_encoded(file_id);
        match self
            .link
            .get_bytes(&format!("/files/serve/{id}"), ATTACHED_LIMIT)?
        {
            (200, bytes) => Ok(bytes),
            (status, bytes) => Err(format!(
                "/files/serve: {status}: {}",
                detail(&String::from_utf8_lossy(&bytes))
            )),
        }
    }

    pub fn working_dir(&self) -> Result<Option<String>, String> {
        match self.link.get("/context/working_dir")? {
            (200, text) => Ok(json(&text)?["path"]
                .as_str()
                .filter(|p| !p.is_empty())
                .map(str::to_string)),
            (status, text) => Err(format!("/context/working_dir: {status}: {}", detail(&text))),
        }
    }

    /// Read ppxai's config file again, `POST /config/reload`, as the web
    /// app's menu does (`/reload` reloads custom commands instead): its
    /// message.
    pub fn reload_config(&self) -> Result<String, String> {
        let body = serde_json::json!({});
        match self.link.post_json("/config/reload", &body, CALL_TIMEOUT)? {
            (200, text) => Ok(json(&text)?["message"]
                .as_str()
                .unwrap_or("Configuration reloaded")
                .to_string()),
            (status, text) => Err(format!("/config/reload: {status}: {}", detail(&text))),
        }
    }

    /// Whether `/undo` has a checkpoint to go back to, `GET
    /// /checkpoint/status`, and if not, ppxai's reason.
    pub fn checkpoint(&self) -> Result<Result<(), String>, String> {
        match self.link.get("/checkpoint/status")? {
            (200, text) => {
                let v = json(&text)?;
                let ready = v["enabled"] == true
                    && v["is_valid"] == true
                    && v["last_checkpoint"].as_str().is_some_and(|c| !c.is_empty());
                Ok(if ready {
                    Ok(())
                } else {
                    Err(v["validity_reason"]
                        .as_str()
                        .filter(|r| !r.is_empty())
                        .unwrap_or("No checkpoint yet")
                        .to_string())
                })
            }
            (status, text) => Err(format!("/checkpoint/status: {status}: {}", detail(&text))),
        }
    }

    /// The context files ppxai loaded for the conversation (`AGENTS.md`,
    /// `CLAUDE.md`, by scope), `GET /context/bootstrap`, and how many of
    /// their hints apply to the provider and model, `GET /context/hints`:
    /// what the web app's hints badge shows.
    pub fn context_files(&self) -> Result<ContextFiles, String> {
        let bootstrap = match self.link.get("/context/bootstrap")? {
            (200, text) => json(&text)?,
            (status, text) => {
                return Err(format!("/context/bootstrap: {status}: {}", detail(&text)));
            }
        };
        let hints = match self.link.get("/context/hints")? {
            (200, text) => json(&text)?,
            (status, text) => return Err(format!("/context/hints: {status}: {}", detail(&text))),
        };
        Ok(ContextFiles::parse(&bootstrap, &hints))
    }

    /// How ppxai's config says to restore the last session when a client
    /// starts: `auto_restore` in `GET /status` (ppxai
    /// `config/features.py`, `get_auto_restore_mode`).
    pub fn auto_restore(&self) -> Result<AutoRestore, String> {
        match self.link.get("/status")? {
            (200, text) => Ok(match json(&text)?["auto_restore"].as_str() {
                Some("always") => AutoRestore::Always,
                Some("never") => AutoRestore::Never,
                _ => AutoRestore::Prompt,
            }),
            (status, text) => Err(format!("/status: {status}: {}", detail(&text))),
        }
    }

    /// The last session ppxai saved, `GET /sessions/last`, if any.
    pub fn last_session(&self) -> Result<Option<LastSession>, String> {
        match self.link.get("/sessions/last")? {
            (200, text) => Ok(LastSession::parse(&json(&text)?["last_session"])),
            (status, text) => Err(format!("/sessions/last: {status}: {}", detail(&text))),
        }
    }

    /// Restore the last session into this slot, `POST /sessions/restore`.
    pub fn restore_last(&self) -> Result<Restored, String> {
        let body = serde_json::json!({});
        match self
            .link
            .post_json("/sessions/restore", &body, CALL_TIMEOUT)?
        {
            (200, text) => Ok(Restored::parse(&json(&text)?)),
            (status, text) => Err(format!("{status}: {}", detail(&text))),
        }
    }

    /// Load the saved session `name` into this slot,
    /// `POST /sessions/load/{name}`.
    pub fn load_session(&self, name: &str) -> Result<Restored, String> {
        let body = serde_json::json!({});
        let path = format!("/sessions/load/{}", encode(name));
        match self.link.post_json(&path, &body, CALL_TIMEOUT)? {
            (200, text) => Ok(Restored::parse(&json(&text)?)),
            (status, text) => Err(format!("{name}: {status}: {}", detail(&text))),
        }
    }

    /// The conversation in this slot as user and assistant turns, `GET
    /// /sessions/current/messages`, to show after a restore or a load.
    /// `None` from a ppxai without the route (before feature/v1.19.5 at
    /// b47c57c9).
    pub fn current_messages(&self) -> Result<Option<Vec<Turn>>, String> {
        match self.link.get("/sessions/current/messages")? {
            (200, text) => Ok(Some(Turn::parse_list(&json(&text)?))),
            (404, _) => Ok(None),
            (status, text) => Err(format!(
                "/sessions/current/messages: {status}: {}",
                detail(&text)
            )),
        }
    }

    /// The saved sessions, `GET /sessions`.
    pub fn sessions(&self) -> Result<Vec<SavedSession>, String> {
        match self.link.get("/sessions")? {
            (200, text) => Ok(SavedSession::parse_list(&json(&text)?)),
            (status, text) => Err(format!("/sessions: {status}: {}", detail(&text))),
        }
    }

    /// A folder's entries, `GET /files/list` (ppxai
    /// `server/routes/files.py`): folders first, without hidden files or
    /// the folders ppxai's file tree ignores. `path` is absolute or
    /// relative to the working directory.
    pub fn list_files(&self, path: &str) -> Result<Listing, String> {
        match self
            .link
            .get(&format!("/files/list?path={}", encode(path)))?
        {
            (200, text) => Ok(Listing::parse(&json(&text)?)),
            (status, text) => Err(format!("{path}: {status}: {}", detail(&text))),
        }
    }

    /// Make `path` the slot's working directory, `POST
    /// /context/working_dir`: where chat's tools and `/task` runs resolve
    /// files. ppxai expands `~`, resolves a relative path against the
    /// current one, and answers 400 for a path that isn't a directory. The
    /// directory it set.
    pub fn set_working_dir(&self, path: &str) -> Result<String, String> {
        let body = serde_json::json!({ "path": path });
        match self
            .link
            .post_json("/context/working_dir", &body, CALL_TIMEOUT)?
        {
            (200, text) => json(&text)?["path"]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("no path in {text}")),
            (status, text) => Err(format!("{status}: {}", detail(&text))),
        }
    }

    /// Answer run `id`, parked in `waiting` with `token`: `POST
    /// /v1/agent/runs/{id}/respond`. To a consent park only `approved:
    /// true` approves; text alone denies, with the text as a note.
    pub fn respond_run(
        &self,
        id: &str,
        token: &str,
        approved: Option<bool>,
        text: Option<&str>,
    ) -> Result<(), String> {
        let path = format!("/v1/agent/runs/{}/respond", encode(id));
        let mut body = serde_json::json!({ "token": token });
        if let Some(approved) = approved {
            body["approved"] = approved.into();
        }
        if let Some(text) = text {
            body["text"] = text.into();
        }
        match self.link.post_json(&path, &body, CALL_TIMEOUT)? {
            (200, _) => Ok(()),
            (status, text) => Err(format!("{status}: {}", detail(&text))),
        }
    }

    /// Continue an interrupted or cancelled `/task` run from its checkpoint,
    /// under the same id: `POST /v1/agent/runs/{id}/resume`. ppxai refuses,
    /// with its reason, when the checkpoint isn't clean.
    pub fn resume_run(&self, id: &str) -> Result<(), String> {
        let path = format!("/v1/agent/runs/{}/resume", encode(id));
        match self
            .link
            .post_json(&path, &serde_json::json!({}), CALL_TIMEOUT)?
        {
            (200..=202, _) => Ok(()),
            (status, text) => Err(format!("{status}: {}", detail(&text))),
        }
    }

    /// One run: `GET /v1/agent/runs/{id}`.
    pub fn run(&self, id: &str) -> Result<Run, String> {
        match self.link.get(&format!("/v1/agent/runs/{}", encode(id)))? {
            (200, text) => Run::parse(&json(&text)?),
            (status, text) => Err(format!("run {id}: {status}: {}", detail(&text))),
        }
    }

    /// The runs `filter` keeps: `GET /v1/agent/runs`.
    pub fn runs(&self, filter: &RunFilter) -> Result<Vec<Run>, String> {
        match self.link.get(&filter.path())? {
            (200, text) => json(&text)?["runs"]
                .as_array()
                .ok_or_else(|| format!("no runs list in {text}"))?
                .iter()
                .map(Run::parse)
                .collect(),
            (status, text) => Err(format!("listing runs: {status}: {}", detail(&text))),
        }
    }

    /// Run `id`'s events after `since`, oldest first: `GET
    /// /v1/agent/runs/{id}/events`, the replay without `live`.
    pub fn run_events(&self, id: &str, since: u64) -> Result<Vec<RunEvent>, String> {
        let path = format!("/v1/agent/runs/{}/events?since={since}", encode(id));
        match self.link.get(&path)? {
            (200, text) => Ok(json(&text)?["events"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(RunEvent::parse)
                .collect()),
            (status, text) => Err(format!("events: {status}: {}", detail(&text))),
        }
    }

    /// Ask run `id` to stop, `POST /v1/agent/runs/{id}/cancel`.
    pub fn cancel_run(&self, id: &str) -> Result<(), String> {
        let path = format!("/v1/agent/runs/{}/cancel", encode(id));
        match self
            .link
            .post_json(&path, &serde_json::json!({}), CALL_TIMEOUT)?
        {
            (200..=202, _) => Ok(()),
            (status, text) => Err(format!("cancel: {status}: {}", detail(&text))),
        }
    }

    /// Take a held result, `POST /v1/agent/runs/{id}/ack`:
    /// `completed_pending_ack` becomes `finalized`, and a finalized run
    /// stays so (200). 409 when the run holds nothing, which the web app's
    /// Collect ignores.
    pub fn ack_run(&self, id: &str) -> Result<(), String> {
        let path = format!("/v1/agent/runs/{}/ack", encode(id));
        match self
            .link
            .post_json(&path, &serde_json::json!({}), CALL_TIMEOUT)?
        {
            (200, _) => Ok(()),
            (status, text) => Err(format!("ack: {status}: {}", detail(&text))),
        }
    }

    /// How run results reach the conversation, `GET /config/execution`'s
    /// `collect`: `auto` (merged when done), `yes` (a Collect button) or
    /// `no`. The web app's default is `yes`.
    pub fn collect_mode(&self) -> Result<String, String> {
        match self.link.get("/config/execution")? {
            (200, text) => Ok(json(&text)?["collect"]
                .as_str()
                .filter(|m| matches!(*m, "auto" | "yes" | "no"))
                .unwrap_or("yes")
                .to_string()),
            (status, text) => Err(format!("/config/execution: {status}: {}", detail(&text))),
        }
    }

    /// Merge run `id`'s result into the slot's active conversation, as a
    /// task and answer pair: `POST /sessions/merge-run-result`.
    pub fn merge(&self, id: &str) -> Result<(), MergeError> {
        let body = serde_json::json!({ "run_id": id });
        match self
            .link
            .post_json("/sessions/merge-run-result", &body, CALL_TIMEOUT)
        {
            Ok((200, _)) => Ok(()),
            Ok((status, text)) => Err(MergeError::parse(status, &text)),
            Err(e) => Err(MergeError::Failed(e)),
        }
    }
}

impl Client {
    /// Send `message` to the slot's conversation, `POST /chat`, and hand
    /// each event tai shows to `on` as it arrives. The body is only the
    /// message, as the web app sends it: naming a provider or model makes
    /// ppxai switch first, which it refuses (500) while an earlier answer is
    /// still running, even an interrupted one. Without them, the request
    /// waits on the slot's chat lock instead. Returns once the stream ends,
    /// or soon after `stop` is set: ppxai sends a keepalive at least every
    /// 5 s, so the reader wakes.
    pub fn chat(
        &self,
        message: &str,
        files: &[Attachment],
        stop: &AtomicBool,
        mut on: impl FnMut(ChatEvent),
    ) -> Result<(), String> {
        let mut body = serde_json::json!({ "message": message });
        // `files`: `FileAttachment`s (ppxai server/models.py), base64.
        if !files.is_empty() {
            body["files"] = files
                .iter()
                .map(|f| {
                    serde_json::json!({
                        "name": f.name,
                        "media_type": f.media_type,
                        "data": attach::base64(&f.bytes),
                    })
                })
                .collect();
        }
        let reader = match self.link.post_stream("/chat", &body)? {
            Ok(reader) => reader,
            Err((status, text)) => return Err(format!("{status}: {}", detail(&text))),
        };
        for line in reader.lines() {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let line = line.map_err(|e| format!("the stream broke: {e}"))?;
            match sse_line(&line) {
                Some(Sse::Done) => return Ok(()),
                Some(Sse::Event(v)) => {
                    if let Some(event) = ChatEvent::parse(&v) {
                        on(event);
                    }
                }
                None => {}
            }
        }
        Ok(())
    }

    /// Switch the slot to `model`, `POST /models`, as the web app's model
    /// picker does: how many messages ppxai cleared from the context, if
    /// any (its default `reset_context`). 409 while an answer is in flight.
    pub fn set_model(&self, model: &str) -> Result<Option<u64>, String> {
        let body = serde_json::json!({ "model": model });
        match self.link.post_json("/models", &body, CALL_TIMEOUT)? {
            (200, text) => Ok(json(&text)?["context_reset"].as_u64()),
            (status, text) => Err(format!("{status}: {}", detail(&text))),
        }
    }

    /// Stop the slot's answer in flight, `POST /interrupt`. Its stream then
    /// ends with the error "Interrupted by user".
    pub fn interrupt(&self) -> Result<(), String> {
        let body = serde_json::json!({});
        match self.link.post_json("/interrupt", &body, CALL_TIMEOUT)? {
            (200, _) => Ok(()),
            (status, text) => Err(format!("/interrupt: {status}: {}", detail(&text))),
        }
    }

    /// Answer a consent request: `y`, `n`, `always` or `never` (ppxai
    /// `common/consent.py`). ppxai matches it to the request by the exact
    /// path or command the request named.
    pub fn consent(&self, request: &Consent, response: &str) -> Result<(), String> {
        let (path, body) = match request {
            Consent::File { path } => (
                "/consent",
                serde_json::json!({ "file_path": path, "response": response }),
            ),
            Consent::Shell {
                command,
                working_dir,
                ..
            } => (
                "/shell-consent",
                serde_json::json!({
                    "command": command,
                    "working_dir": working_dir,
                    "response": response,
                }),
            ),
        };
        match self.link.post_json(path, &body, CALL_TIMEOUT)? {
            (200, _) => Ok(()),
            (status, text) => Err(format!("{path}: {status}: {}", detail(&text))),
        }
    }

    /// The slot's synced state, `GET /state`: what `state_sync` events
    /// would report, for a client that hasn't seen one yet (the web app
    /// reads it when it connects).
    pub fn state(&self) -> Result<StateSync, String> {
        match self.link.get("/state")? {
            (200, text) => Ok(StateSync::from_fields(&json(&text)?)),
            (status, text) => Err(format!("/state: {status}: {}", detail(&text))),
        }
    }

    /// Whether the conversation's tools are on, `GET /tools`. ppxai starts
    /// a slot with them off.
    pub fn tools(&self) -> Result<bool, String> {
        match self.link.get("/tools")? {
            (200, text) => json(&text)?["enabled"]
                .as_bool()
                .ok_or_else(|| format!("/tools has no enabled: {text}")),
            (status, text) => Err(format!("/tools: {status}: {}", detail(&text))),
        }
    }

    /// Turn the conversation's tools on or off, `POST /tools`: whether
    /// they're on now.
    pub fn set_tools(&self, enabled: bool) -> Result<bool, String> {
        let body = serde_json::json!({ "enabled": enabled });
        match self.link.post_json("/tools", &body, CALL_TIMEOUT)? {
            (200, text) => json(&text)?["enabled"]
                .as_bool()
                .ok_or_else(|| format!("/tools has no enabled: {text}")),
            (status, text) => Err(format!("/tools: {status}: {}", detail(&text))),
        }
    }

    /// Suggestions for the text before the caret, `POST /complete`: `@`
    /// references (files, `@git`, `@tree`, …) and slash commands'
    /// arguments (paths, models, run ids), as the web app asks (ppxai
    /// `server/routes/completion.py`, `engine/completion.py`).
    pub fn complete(&self, before: &str) -> Result<Vec<Completion>, String> {
        let body = serde_json::json!({ "buffer": before, "cursor": -1, "client": COMMAND_CLIENT });
        match self.link.post_json("/complete", &body, CALL_TIMEOUT)? {
            (200, text) => Ok(Completion::parse_list(&json(&text)?)),
            (status, text) => Err(format!("/complete: {status}: {}", detail(&text))),
        }
    }

    /// ppxai's slash commands as this client sees them, `GET /commands`.
    pub fn commands(&self) -> Result<Roster, String> {
        let path = format!("/commands?client={COMMAND_CLIENT}");
        match self.link.get(&path)? {
            (200, text) => Roster::parse(&json(&text)?),
            (status, text) => Err(format!("/commands: {status}: {}", detail(&text))),
        }
    }

    /// Run slash command `name` on the server, `POST /command/<name>`. An
    /// unknown name gets ppxai's own 404 message.
    pub fn command(&self, name: &str, args: &str) -> Result<CommandOutcome, String> {
        let body = serde_json::json!({ "args": args, "client": COMMAND_CLIENT });
        let path = format!("/command/{}", encode(name));
        match self.link.post_json(&path, &body, COMMAND_TIMEOUT)? {
            (200, text) => Ok(CommandOutcome::parse(&json(&text)?)),
            (_, text) => Err(detail(&text)),
        }
    }
}

/// `GET /usage`: the session's running totals (ppxai `engine.get_usage`),
/// which the web app's usage badge shows (`updateUsage`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub prompt: u64,
    pub completion: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Estimated, in dollars; 0 for free and local models.
    pub cost: f64,
}

impl Usage {
    fn parse(v: &Value) -> Self {
        let n = |key: &str| v[key].as_u64().unwrap_or(0);
        Self {
            prompt: n("prompt_tokens"),
            completion: n("completion_tokens"),
            cache_read: n("cache_read_input_tokens"),
            cache_write: n("cache_creation_input_tokens"),
            cost: v["estimated_cost"].as_f64().unwrap_or(0.0),
        }
    }

    /// "1.2K↓/0.5K↑ $0.0045", as the web app's badge reads
    /// (`web/shared/formatters.js`, `formatUsageBadge`): input down, output
    /// up, cached input in brackets, and no cost when it's 0.
    pub fn label(&self) -> String {
        let k = |n: u64| {
            if n >= 1000 {
                format!("{:.1}K", n as f64 / 1000.0)
            } else {
                n.to_string()
            }
        };
        let cached = self.cache_read + self.cache_write;
        let tokens = if cached > 0 {
            format!(
                "{}↓ ({} cached)/{}↑",
                k(self.prompt + cached),
                k(cached),
                k(self.completion)
            )
        } else {
            format!("{}↓/{}↑", k(self.prompt), k(self.completion))
        };
        if self.cost > 0.0 {
            format!("{tokens} ${:.4}", self.cost)
        } else {
            tokens
        }
    }

    /// The badge's tooltip, as the web app's.
    pub fn tip(&self) -> String {
        format!(
            "This session's tokens and estimated cost\nPrompt: {}, Cache read: {}, Cache write: {}, Completion: {}, Cost: ${:.4}",
            self.prompt, self.cache_read, self.cache_write, self.completion, self.cost
        )
    }
}

/// `GET /context/info`: the conversation's estimated tokens against the
/// model's context window (ppxai `engine/session_ops.py`).
#[derive(Clone, Debug, PartialEq)]
pub struct ContextInfo {
    pub tokens: u64,
    pub limit: u64,
    pub percent: f64,
    /// Files attached with `@file` and the like.
    pub attached: usize,
}

impl ContextInfo {
    fn parse(v: &Value) -> Self {
        Self {
            tokens: v["estimated_tokens"].as_u64().unwrap_or(0),
            // The web app's fallback.
            limit: v["context_limit"].as_u64().unwrap_or(128_000),
            percent: v["usage_percent"].as_f64().unwrap_or(0.0),
            attached: v["injected_contexts"].as_array().map_or(0, Vec::len),
        }
    }

    /// "12% (15K/128K)", as the web app's badge reads.
    pub fn label(&self) -> String {
        format!(
            "Context {:.0}% ({}/{})",
            self.percent,
            short_tokens(self.tokens),
            short_tokens(self.limit)
        )
    }
}

/// Tokens as the web app writes them: 15K from 1,000 up.
fn short_tokens(n: u64) -> String {
    if n >= 1000 {
        format!("{:.0}K", n as f64 / 1000.0)
    } else {
        n.to_string()
    }
}

/// ppxai's command roster (`CommandFactory.roster`, ppxai ADR 0007).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Roster {
    pub commands: Vec<CommandSpec>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandSpec {
    pub name: String,
    pub aliases: Vec<String>,
    pub description: String,
    pub usage: String,
    pub hidden: bool,
    /// Whether the client runs it (`dispatch: "client"`) instead of
    /// sending it to `POST /command/<name>`.
    pub client_dispatch: bool,
    /// The client behaviour ppxai binds to it, such as `run.controller` or
    /// `coding.stream`; the client owns the code.
    pub client_action: Option<String>,
    /// The subcommands whose value is a secret, never to be echoed.
    pub sensitive: Vec<String>,
    /// The subcommand names.
    pub subcommands: Vec<String>,
}

impl Roster {
    fn parse(v: &Value) -> Result<Self, String> {
        let list = v["commands"]
            .as_array()
            .ok_or_else(|| format!("/commands has no commands: {v}"))?;
        let strings = |v: &Value| -> Vec<String> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect()
        };
        let commands = list
            .iter()
            .filter_map(|c| {
                let subs = c["subcommands"].as_array().cloned().unwrap_or_default();
                Some(CommandSpec {
                    name: c["name"].as_str()?.to_string(),
                    aliases: strings(&c["aliases"]),
                    description: c["description"].as_str().unwrap_or_default().to_string(),
                    usage: c["usage"].as_str().unwrap_or_default().to_string(),
                    hidden: c["hidden"].as_bool().unwrap_or(false),
                    client_dispatch: c["dispatch"] == "client",
                    client_action: c["client_action"].as_str().map(str::to_string),
                    sensitive: subs
                        .iter()
                        .filter(|s| s["sensitive"] == true)
                        .filter_map(|s| s["name"].as_str().map(str::to_string))
                        .collect(),
                    subcommands: subs
                        .iter()
                        .filter_map(|s| s["name"].as_str().map(str::to_string))
                        .collect(),
                })
            })
            .collect();
        Ok(Self { commands })
    }

    /// The command `name` (without the slash) names, by name or alias,
    /// ignoring case.
    pub fn resolve(&self, name: &str) -> Option<&CommandSpec> {
        let name = name.to_ascii_lowercase();
        self.commands
            .iter()
            .find(|c| c.name == name || c.aliases.contains(&name))
    }
}

/// What `POST /command/<name>` answered: its result as Markdown, whether it
/// failed, and the state it changed.
#[derive(Debug, PartialEq)]
pub struct CommandOutcome {
    pub ok: bool,
    /// The result's `status` was `error`.
    pub error: bool,
    pub markdown: String,
    /// What the envelope's `state_sync` events changed.
    pub state: StateSync,
    /// The envelope's side effects that tai-gui acts on, in order.
    pub effects: Vec<SideEffect>,
    /// A `FileViewResult`'s file and text (`/show` of a text file), which
    /// an `open_viewer` side effect shows.
    pub file: Option<FileText>,
    /// `/show` of Markdown, structured data or a table: the typed result
    /// for a file, which a viewer tab shows. The same result types without
    /// a file (`/sessions`, `/tools`, `/help`) stay in the chat.
    pub view: Option<FileView>,
}

/// What `/show` read from a file, as ppxai parsed it
/// (`commands/display.py`, `handle_show`).
#[derive(Clone, Debug, PartialEq)]
pub enum FileView {
    /// A `MarkdownResult` with its `filepath`.
    Markdown { path: String, text: String },
    /// A `TreeResult` of JSON, YAML, TOML or HCL; `source` is the file's
    /// text, for the Source toggle.
    Tree {
        path: String,
        root: TreeNode,
        source: Option<String>,
    },
    /// A `TableResult` of CSV or TSV.
    Table {
        path: String,
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
        source: Option<String>,
    },
}

/// A node of a `TreeResult`: `{label, children}`.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeNode {
    pub label: String,
    pub children: Vec<TreeNode>,
}

impl TreeNode {
    fn parse(v: &Value) -> Self {
        Self {
            label: v["label"].as_str().unwrap_or_default().to_string(),
            children: v["children"]
                .as_array()
                .into_iter()
                .flatten()
                .map(Self::parse)
                .collect(),
        }
    }
}

impl FileView {
    /// The viewer for a result, when it's `/show` of a file: its path is
    /// in `filepath` (Markdown) or `metadata.filepath` (tree, table).
    fn parse(r: &Value) -> Option<Self> {
        let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let meta_path = || text(&r["metadata"]["filepath"]);
        let source = text(&r["metadata"]["content"]);
        match r["type"].as_str()? {
            "MarkdownResult" => Some(Self::Markdown {
                path: text(&r["filepath"])?,
                text: r["content"].as_str().unwrap_or_default().to_string(),
            }),
            "TreeResult" => Some(Self::Tree {
                path: meta_path()?,
                root: TreeNode::parse(&r["root"]),
                source,
            }),
            "TableResult" => {
                let path = meta_path()?;
                let columns: Vec<String> = r["columns"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|c| c.as_str().map_or_else(|| c.to_string(), str::to_string))
                    .collect();
                let rows = r["rows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|row| {
                        row.as_array()
                            .into_iter()
                            .flatten()
                            .map(|c| match c {
                                Value::String(s) => s.clone(),
                                Value::Null => String::new(),
                                other => other.to_string(),
                            })
                            .collect()
                    })
                    .collect();
                Some(Self::Table {
                    path,
                    columns,
                    rows,
                    source,
                })
            }
            _ => None,
        }
    }

    pub fn path(&self) -> &str {
        match self {
            Self::Markdown { path, .. } | Self::Tree { path, .. } | Self::Table { path, .. } => {
                path
            }
        }
    }
}

/// A file's text as ppxai read it.
#[derive(Debug, PartialEq)]
pub struct FileText {
    pub path: String,
    pub text: String,
    /// ppxai's name for its language, such as `python`.
    pub language: Option<String>,
}

impl CommandOutcome {
    fn parse(v: &Value) -> Self {
        let mut state = StateSync::default();
        for event in v["events"].as_array().into_iter().flatten() {
            state.merge_event(event);
        }
        Self {
            ok: v["ok"].as_bool().unwrap_or(true),
            error: v["result"]["status"] == "error",
            markdown: result_markdown(&v["result"]),
            state,
            effects: v["side_effects"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(SideEffect::parse)
                .collect(),
            view: FileView::parse(&v["result"]),
            file: (v["result"]["type"] == "FileViewResult")
                .then(|| {
                    let r = &v["result"];
                    Some(FileText {
                        path: r["filepath"]
                            .as_str()
                            .filter(|p| !p.is_empty())?
                            .to_string(),
                        text: r["content"].as_str().unwrap_or_default().to_string(),
                        language: r["language"].as_str().map(str::to_string),
                    })
                })
                .flatten(),
        }
    }
}

/// The context files ppxai loaded, and the hints that apply.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContextFiles {
    /// Each file: its path, its scope (global, project, subdir) and size.
    pub files: Vec<(String, String, u64)>,
    /// Provider and model hints that apply now.
    pub hints: usize,
}

impl ContextFiles {
    fn parse(bootstrap: &Value, hints: &Value) -> Self {
        let count = |key: &str| hints[key].as_array().map_or(0, Vec::len);
        Self {
            files: bootstrap["sources"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| {
                    Some((
                        s["path"].as_str()?.to_string(),
                        s["scope"].as_str().unwrap_or_default().to_string(),
                        s["size"].as_u64().unwrap_or(0),
                    ))
                })
                .collect(),
            hints: count("provider_hints") + count("model_hints"),
        }
    }
}

/// ppxai's `auto_restore` setting: restore the last session silently, ask,
/// or never.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoRestore {
    Always,
    Prompt,
    Never,
}

/// The last session ppxai saved, from `GET /sessions/last`.
#[derive(Clone, Debug, PartialEq)]
pub struct LastSession {
    pub name: String,
    pub messages: u64,
    /// It was saved while a turn was running: tai or ppxai stopped
    /// mid-answer.
    pub interrupted: bool,
}

impl LastSession {
    fn parse(v: &Value) -> Option<Self> {
        Some(Self {
            name: v["name"].as_str().filter(|n| !n.is_empty())?.to_string(),
            messages: v["message_count"].as_u64().unwrap_or(0),
            interrupted: v["dirty"].as_bool().unwrap_or(false),
        })
    }
}

/// A session restored or loaded into a slot: its name, its size, and the
/// state it brought back (folder, tools, provider, model).
#[derive(Clone, Debug, PartialEq)]
pub struct Restored {
    pub name: String,
    pub messages: u64,
    pub state: StateSync,
}

impl Restored {
    fn parse(v: &Value) -> Self {
        let mut state = StateSync::from_fields(v);
        for event in v["events"].as_array().into_iter().flatten() {
            state.merge_event(event);
        }
        Self {
            name: v["name"].as_str().unwrap_or_default().to_string(),
            messages: v["message_count"].as_u64().unwrap_or(0),
            state,
        }
    }
}

/// A user or assistant turn of a restored conversation, from `GET
/// /sessions/current/messages` (ppxai `server/routes/sessions.py`,
/// `transcript_turns`): tool and system messages aren't in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    /// The user's, or else the assistant's.
    pub user: bool,
    pub text: String,
    /// The names of the files attached to it.
    pub attachments: Vec<String>,
}

impl Turn {
    fn parse_list(v: &Value) -> Vec<Self> {
        v["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let user = match m["role"].as_str()? {
                    "user" => true,
                    "assistant" => false,
                    _ => return None,
                };
                Some(Self {
                    user,
                    text: m["text"].as_str().unwrap_or_default().to_string(),
                    attachments: m["attachments"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|a| a["name"].as_str())
                        .filter(|n| !n.is_empty())
                        .map(str::to_string)
                        .collect(),
                })
            })
            .collect()
    }
}

/// A saved session, from `GET /sessions`.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedSession {
    pub name: String,
    pub messages: u64,
    pub provider: String,
    pub model: String,
    /// ISO 8601, as ppxai wrote it.
    pub saved_at: Option<String>,
    pub created_at: Option<String>,
}

impl SavedSession {
    fn parse_list(v: &Value) -> Vec<Self> {
        let text = |s: &Value| s.as_str().filter(|t| !t.is_empty()).map(str::to_string);
        v["sessions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| {
                Some(Self {
                    name: text(&s["name"])?,
                    messages: s["message_count"].as_u64().unwrap_or(0),
                    provider: text(&s["provider"]).unwrap_or_default(),
                    model: text(&s["model"]).unwrap_or_default(),
                    saved_at: text(&s["saved_at"]),
                    created_at: text(&s["created_at"]),
                })
            })
            .collect()
    }
}

/// A folder's entries from `GET /files/list`.
#[derive(Clone, Debug, PartialEq)]
pub struct Listing {
    pub files: Vec<FileEntry>,
}

/// One entry of a folder; a folder's name ends in `/`.
#[derive(Clone, Debug, PartialEq)]
pub struct FileEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
}

impl Listing {
    fn parse(v: &Value) -> Self {
        Self {
            files: v["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| {
                    Some(FileEntry {
                        name: f["name"].as_str()?.to_string(),
                        is_dir: f["is_dir"].as_bool().unwrap_or(false),
                        size: f["size"].as_u64(),
                    })
                })
                .collect(),
        }
    }
}

/// One suggestion from `POST /complete` (ppxai `engine/completion.py`).
#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    /// What replaces the typed part.
    pub text: String,
    /// What the list shows.
    pub display: String,
    pub description: String,
    /// A folder: no space after it, so the path can go on.
    pub dir: bool,
    /// Where the typed part starts, in characters back from the caret
    /// (negative).
    pub replace_start: i64,
}

impl Completion {
    fn parse_list(v: &Value) -> Vec<Self> {
        v["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| {
                // A file's `text` is its path from the working folder,
                // quoted as `@"..."` when it has a space (ppxai
                // feature/v1.19.5 at b47c57c9, "feat(completion,sessions):
                // @ completion inserts the path; ..."), so it goes in as
                // ppxai wrote it.
                let text = item["text"].as_str()?.to_string();
                let description = item["description"].as_str().unwrap_or_default();
                Some(Self {
                    display: item["display"].as_str().unwrap_or(&text).to_string(),
                    description: description.to_string(),
                    dir: item["kind"] == "dir",
                    replace_start: item["replace_start"].as_i64().unwrap_or(0),
                    text,
                })
            })
            .collect()
    }
}

/// The most of an attached file tai-gui fetches to show it: ppxai stores
/// attachments of up to 10 MB (`server/models.py`).
const ATTACHED_LIMIT: u64 = 16 * 1024 * 1024;

/// `id` with everything but unreserved characters percent-encoded, for a
/// path segment.
fn url_encoded(id: &str) -> String {
    id.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A run in ppxai's `background_agents`: an active `/v1/agent` run.
#[derive(Clone, Debug, PartialEq)]
pub struct BackgroundRun {
    pub id: String,
    pub status: String,
    pub task: String,
}

/// A file in ppxai's `context_attachments`: one attached to the
/// conversation (`engine/artifact_projections.py`).
#[derive(Clone, Debug, PartialEq)]
pub struct ContextAttachment {
    pub name: String,
    /// "image", "pdf" or "file".
    pub kind: String,
    pub media_type: String,
    pub file_id: String,
}

/// The fields of ppxai's AppState that tai-gui follows, as `state_sync`
/// and `working_dir_changed` events report them (ppxai `engine/client.py`,
/// `SSE_SYNC_FIELDS`). ppxai queues them as they change and sends them in
/// the next `/chat` stream or command envelope. None is "not reported".
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StateSync {
    pub working_dir: Option<String>,
    pub tools_enabled: Option<bool>,
    pub provider: Option<String>,
    pub model: Option<String>,
    /// `model_supports_vision`: whether the model reads images, as ppxai's
    /// model facts say (`engine/provider_ops.py`, `set_model`).
    pub vision: Option<bool>,
    pub tools_verbose: Option<bool>,
    pub debug_log: Option<bool>,
    /// `background_agents`: the active `/v1/agent` runs, server-wide.
    pub background: Option<Vec<BackgroundRun>>,
    /// `context_attachments`: the files attached to the conversation.
    pub attachments: Option<Vec<ContextAttachment>>,
}

impl StateSync {
    /// Take what a `state_sync` or `working_dir_changed` event reports;
    /// a later event wins.
    fn merge_event(&mut self, event: &Value) -> bool {
        let data = &event["data"];
        let string = |key: &str| {
            data[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        match event["type"].as_str() {
            Some("working_dir_changed") => {
                self.working_dir = string("path").or(self.working_dir.take());
                true
            }
            Some("state_sync") => {
                self.merge(Self::from_fields(data));
                true
            }
            _ => false,
        }
    }

    /// The fields as a `state_sync` event's data or `GET /state` give
    /// them.
    fn from_fields(data: &Value) -> Self {
        let string = |key: &str| {
            data[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        Self {
            working_dir: string("working_dir"),
            tools_enabled: data["tools_enabled"].as_bool(),
            provider: string("provider"),
            model: string("model"),
            vision: data["model_supports_vision"].as_bool(),
            tools_verbose: data["tools_verbose"].as_bool(),
            debug_log: data["debug_log"].as_bool(),
            background: data["background_agents"].as_array().map(|runs| {
                runs.iter()
                    .map(|r| BackgroundRun {
                        id: r["run_id"].as_str().unwrap_or_default().to_string(),
                        status: r["status"].as_str().unwrap_or_default().to_string(),
                        task: r["task"].as_str().unwrap_or_default().to_string(),
                    })
                    .collect()
            }),
            attachments: data["context_attachments"].as_array().map(|files| {
                files
                    .iter()
                    .map(|f| ContextAttachment {
                        name: f["name"].as_str().unwrap_or("file").to_string(),
                        kind: f["kind"].as_str().unwrap_or("file").to_string(),
                        media_type: f["media_type"].as_str().unwrap_or_default().to_string(),
                        file_id: f["file_id"].as_str().unwrap_or_default().to_string(),
                    })
                    .collect()
            }),
        }
    }

    /// Later reports win.
    pub fn merge(&mut self, later: StateSync) {
        self.working_dir = later.working_dir.or(self.working_dir.take());
        self.tools_enabled = later.tools_enabled.or(self.tools_enabled);
        self.provider = later.provider.or(self.provider.take());
        self.model = later.model.or(self.model.take());
        self.vision = later.vision.or(self.vision);
        self.tools_verbose = later.tools_verbose.or(self.tools_verbose);
        self.debug_log = later.debug_log.or(self.debug_log);
        self.background = later.background.or(self.background.take());
        self.attachments = later.attachments.or(self.attachments.take());
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A command's side effect that tai-gui acts on (ppxai
/// `commands/results.py`, `SideEffectKind`; the payload's keys sit beside
/// `kind`). The kinds are an open set: others are left out.
#[derive(Clone, Debug, PartialEq)]
pub enum SideEffect {
    /// `show_image`: `/show` of an image.
    ShowImage(String),
    /// `open_viewer`: `/show` of a text file, whose text is the
    /// result's (`CommandOutcome::file`).
    View(String),
    /// `open_terminal` (`/terminal`), or `run_shell` with the command to
    /// type into it. `cwd` is where a new terminal starts; `name` is the
    /// terminal's alias (ADR 0013), None for the one that last had the
    /// focus.
    Terminal {
        cwd: Option<String>,
        command: Option<String>,
        name: Option<String>,
    },
    /// `open_editor` (`/edit`): the file to edit, at a line and column
    /// when given.
    Edit {
        path: String,
        line: Option<u32>,
        column: Option<u32>,
    },
    /// `refresh_command_roster`: `/reload` changed the commands.
    RefreshRoster,
    /// `show_pdf`: `/show` of a PDF, which tai-gui opens in the system's
    /// viewer (the owner's choice, 2026-11-28).
    ShowPdf(String),
    /// `set_theme`: the name of a theme.
    Theme(String),
    /// `copy_to_clipboard`.
    Copy(String),
    /// `notify`: a message, an error when `error` is set.
    Notify { message: String, error: bool },
    /// `prompt_quick_pick`: the command needs one of `items` (label,
    /// value) to go on, and the chosen value is its next args: the client
    /// runs `/<command> <value>` (ppxai ADR 0001's stateless resume).
    Pick {
        title: String,
        command: String,
        items: Vec<(String, String)>,
    },
    /// `prompt_text`: the command needs a reply to go on. The client runs
    /// `/<command> <args>` with `resume_args(original, reply)`.
    Ask {
        /// The title, else the question.
        heading: String,
        /// The question, when there's a title above it.
        question: Option<String>,
        command: String,
        original: String,
        placeholder: String,
    },
}

/// How many questions in a row a command may ask before the client stops
/// answering (ppxai `commands/results.py`, `MAX_PROMPT_RESUME_DEPTH`):
/// each resume is a fresh command, so one that always asks would loop.
pub const MAX_PROMPT_RESUME_DEPTH: usize = 5;

/// The args a `prompt_text` reply resumes with: the original args and the
/// reply joined by an em dash, the wire contract handlers split on (ppxai
/// `commands/results.py`, `prompt_text_resume_args`).
pub fn resume_args(original: &str, reply: &str) -> String {
    let (original, reply) = (original.trim(), reply.trim());
    match (original.is_empty(), reply.is_empty()) {
        (_, true) => original.to_string(),
        (true, false) => reply.to_string(),
        (false, false) => format!("{original} — {reply}"),
    }
}

impl SideEffect {
    fn parse(v: &Value) -> Option<Self> {
        let string = |key: &str| {
            v[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        Some(match v["kind"].as_str()? {
            "show_image" => Self::ShowImage(string("filepath")?),
            "open_viewer" => Self::View(string("filepath")?),
            "open_terminal" => Self::Terminal {
                cwd: string("cwd"),
                command: None,
                name: string("name"),
            },
            "run_shell" => Self::Terminal {
                cwd: string("cwd"),
                command: string("command"),
                name: string("name"),
            },
            "open_editor" => {
                let number = |key: &str| v[key].as_u64().and_then(|n| u32::try_from(n).ok());
                Self::Edit {
                    path: string("filepath")?,
                    line: number("line"),
                    column: number("column"),
                }
            }
            "refresh_command_roster" => Self::RefreshRoster,
            "show_pdf" => Self::ShowPdf(string("filepath")?),
            // The checks of ppxai's parse_quick_pick: no command or no
            // usable item can't resume, so it's left out.
            "prompt_quick_pick" => {
                let items: Vec<_> = v["items"]
                    .as_array()?
                    .iter()
                    .filter_map(|item| {
                        let value = item["value"].as_str()?.to_string();
                        let label = item["label"]
                            .as_str()
                            .filter(|l| !l.is_empty())
                            .map_or_else(|| value.clone(), str::to_string);
                        Some((label, value))
                    })
                    .collect();
                if items.is_empty() {
                    return None;
                }
                Self::Pick {
                    title: string("title").unwrap_or_else(|| "Pick one".into()),
                    command: resume_command(v)?,
                    items,
                }
            }
            // As the web app shows it (web/shared/side-effects.js): the
            // title, else the question, with the question under a title.
            "prompt_text" => {
                let (title, question) = (string("title"), string("question"));
                Self::Ask {
                    heading: title
                        .clone()
                        .or(question.clone())
                        .unwrap_or_else(|| "More detail needed".into()),
                    question: title.and(question),
                    command: resume_command(v)?,
                    original: string("original_args").unwrap_or_default(),
                    placeholder: string("placeholder").unwrap_or_default(),
                }
            }
            "set_theme" => Self::Theme(string("name")?),
            "copy_to_clipboard" => Self::Copy(v["text"].as_str()?.to_string()),
            "notify" => {
                let level = v["level"].as_str().unwrap_or("info");
                let message = string("message")?;
                match level {
                    "error" => Self::Notify {
                        message,
                        error: true,
                    },
                    "warn" | "warning" => Self::Notify {
                        message: format!("Warning: {message}"),
                        error: false,
                    },
                    _ => Self::Notify {
                        message,
                        error: false,
                    },
                }
            }
            _ => return None,
        })
    }
}

/// A prompt's `command_to_resume`, None when it's missing or blank.
fn resume_command(v: &Value) -> Option<String> {
    let command = v["command_to_resume"].as_str()?.trim();
    (!command.is_empty()).then(|| command.to_string())
}

/// A `CommandResult.to_dict()` as Markdown (ppxai `commands/results.py`),
/// the way the web app's `ResultRenderer` shows each type. An unknown type
/// shows its message, or its JSON.
fn result_markdown(r: &Value) -> String {
    let message = r["message"].as_str().unwrap_or_default();
    let mut parts: Vec<String> = Vec::new();
    let title = |parts: &mut Vec<String>| {
        if !message.is_empty() {
            parts.push(format!("**{}**", escape_markdown(message)));
        }
    };
    let cell = |v: &Value| -> String {
        let text = match v {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        escape_markdown(&text).replace('\n', " ")
    };
    match r["type"].as_str().unwrap_or_default() {
        "MarkdownResult" => match r["content"].as_str() {
            Some(content) => parts.push(content.to_string()),
            None => title(&mut parts),
        },
        "CompositeResult" => {
            title(&mut parts);
            for sub in r["results"].as_array().into_iter().flatten() {
                parts.push(result_markdown(sub));
            }
        }
        "TableResult" => {
            title(&mut parts);
            let columns: Vec<String> = r["columns"]
                .as_array()
                .into_iter()
                .flatten()
                .map(cell)
                .collect();
            let rows = r["rows"].as_array().cloned().unwrap_or_default();
            if !columns.is_empty() && !rows.is_empty() {
                let mut table = format!(
                    "| {} |\n|{}\n",
                    columns.join(" | "),
                    "---|".repeat(columns.len())
                );
                for row in &rows {
                    let cells: Vec<String> = match row {
                        Value::Array(cells) => cells.iter().map(cell).collect(),
                        Value::Object(map) => columns
                            .iter()
                            .map(|c| map.get(c).map(cell).unwrap_or_default())
                            .collect(),
                        other => vec![cell(other)],
                    };
                    table.push_str(&format!("| {} |\n", cells.join(" | ")));
                }
                parts.push(table);
            }
        }
        "KeyValueResult" => {
            title(&mut parts);
            let pairs: Vec<String> = r["pairs"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, v)| format!("- **{}:** {}", escape_markdown(k), cell(v)))
                .collect();
            if !pairs.is_empty() {
                parts.push(pairs.join("\n"));
            }
        }
        "ListResult" => {
            title(&mut parts);
            let items: Vec<String> = r["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| format!("- {}", cell(item.get("text").unwrap_or(item))))
                .collect();
            if !items.is_empty() {
                parts.push(items.join("\n"));
            }
        }
        // A TreeResult is /show of JSON, YAML, TOML or HCL, among others;
        // the web app shows it as it shows a directory tree
        // (web/shared/result-renderer.js).
        "DirectoryTreeResult" | "TreeResult" => {
            let mut lines = Vec::new();
            tree_lines(&r["root"], 0, &mut lines);
            if !lines.is_empty() {
                parts.push(format!("```text\n{}\n```", lines.join("\n")));
            }
            title(&mut parts);
        }
        _ => {
            title(&mut parts);
            if parts.is_empty() && !r.is_null() {
                parts.push(format!(
                    "```json\n{}\n```",
                    serde_json::to_string_pretty(r).unwrap_or_default()
                ));
            }
        }
    }
    match &r["details"] {
        Value::String(d) if !d.is_empty() => parts.push(escape_markdown(d)),
        Value::Array(list) if !list.is_empty() => parts.push(
            list.iter()
                .map(|d| format!("- {}", cell(d)))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        _ => {}
    }
    parts.join("\n\n")
}

/// A tree result's node and its children, indented, at most 500 lines: a
/// tree of a home directory has thousands.
fn tree_lines(node: &Value, depth: usize, out: &mut Vec<String>) {
    const MAX: usize = 500;
    let Some(label) = node["label"].as_str() else {
        return;
    };
    if out.len() == MAX {
        out.push("…".into());
        return;
    }
    if out.len() > MAX {
        return;
    }
    out.push(format!("{}{label}", "  ".repeat(depth)));
    for child in node["children"].as_array().into_iter().flatten() {
        tree_lines(child, depth + 1, out);
    }
}

/// Text from the server shown as Markdown without being read as Markdown:
/// its punctuation escaped.
fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(
            ch,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '|' | '~'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// One line of an SSE stream that carries something: ppxai frames each
/// event as `data: {json}` and ends with `data: [DONE]`, sends `: keepalive`
/// comments, and uses no `event:` lines (ppxai `server/streaming.py`).
#[derive(Debug, PartialEq)]
enum Sse {
    Event(Value),
    Done,
}

fn sse_line(line: &str) -> Option<Sse> {
    let data = line.strip_prefix("data:")?.trim_start();
    if data == "[DONE]" {
        return Some(Sse::Done);
    }
    match serde_json::from_str(data) {
        Ok(v) => Some(Sse::Event(v)),
        Err(e) => {
            tracing::warn!("chat: an SSE line that isn't JSON ({e}): {data}");
            None
        }
    }
}

/// An event of a `/chat` stream that tai shows (ppxai `EventType`,
/// `engine/types.py`). The others, such as `state_sync` and the agent
/// loop's, are dropped.
#[derive(Debug, PartialEq)]
pub enum ChatEvent {
    /// The answer starts; the model answering.
    Start {
        model: Option<String>,
    },
    Chunk(String),
    Reasoning(String),
    /// The answer is complete. `text` is the whole of it, empty when ppxai
    /// had none to give; tokens are this turn's, and so are the sources its
    /// `[n]` markers cite (ppxai ADR 0019; none when it cited nothing).
    End {
        text: String,
        tokens: Option<u64>,
        sources: Vec<Source>,
    },
    Tool(ToolStep),
    /// `agent_intermediate_prose`: what the model said between tool steps.
    /// With tools on, ppxai calls the model without streaming
    /// (`engine/chat.py` `chat_with_tools`), so this is all that shows
    /// until the answer arrives whole in `End`.
    Prose(String),
    Consent(Consent),
    /// `status`: a line for the transcript.
    Status(String),
    /// `info`: what the engine is doing, while the answer is still empty.
    Info(String),
    Warning(String),
    /// `error`; an interrupted stream ends with "Interrupted by user".
    Error(String),
    /// `display_file`: the `display_file` tool showed this file, by its
    /// absolute path (ppxai `engine/chat.py`).
    Display(String),
    /// `state_sync` or `working_dir_changed`: ppxai's state changed, by a
    /// tool or by a command run before this turn.
    State(StateSync),
    /// `provider_throttled`: the provider refused for rate or quota (HTTP
    /// 429 or 403), as a message saying so. It ends the answer.
    Throttled(String),
    /// `agent_run_complete` of a turn whose tools were cut short: the
    /// reasons, as ppxai's `ToolGuardReason` values (`engine/types.py`).
    Degraded(Vec<String>),
    /// `agent_run_error` for a reason no other event reports, such as
    /// `zombie` (too many tool failures in a row): what happened.
    Stopped(String),
    /// `tool_group_start`: a step of the tool loop starts, with this many
    /// tool calls (ppxai `engine/chat.py`).
    StepStart {
        step: u64,
        calls: u64,
    },
    /// `tool_group_end`: the step's tools, and whether all succeeded.
    StepEnd {
        step: u64,
        tools: Vec<String>,
        ok: bool,
    },
    /// `context_injected`: ppxai attached a file to the message, as the
    /// web app's badge shows it: its source, language, size in characters
    /// and whether it was cut.
    Attached {
        source: String,
        language: Option<String>,
        size: Option<u64>,
        truncated: bool,
    },
}

/// A tool call, its result or its error, as `tool_call`, `tool_result`
/// and `tool_error` carry them.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolStep {
    pub kind: ToolKind,
    pub tool: String,
    /// The call's arguments, the result or the error, as text.
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ToolKind {
    Call,
    Result,
    Error,
}

/// What a `consent_request` asks to do (ppxai `engine/consent_ops.py`).
/// Unanswered, ppxai denies it after 300 s for a file, 60 s for a command.
#[derive(Clone, Debug, PartialEq)]
pub enum Consent {
    /// Edit a file; the path is resolved and absolute.
    File { path: String },
    /// Run a shell command. ppxai asks only for commands it doesn't rate
    /// `safe`, and refuses `never` ones without asking.
    Shell {
        command: String,
        working_dir: String,
        risk: Option<String>,
    },
}

impl ChatEvent {
    fn parse(v: &Value) -> Option<Self> {
        let data = &v["data"];
        let string = || match data {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        let text = |value: &Value| match value {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
        };
        let tool = |kind, key| {
            Some(Self::Tool(ToolStep {
                kind,
                tool: data["tool"].as_str().unwrap_or("?").to_string(),
                detail: text(&data[key]),
            }))
        };
        match v["type"].as_str()? {
            "stream_start" => Some(Self::Start {
                model: data["model"].as_str().map(str::to_string),
            }),
            "stream_chunk" => Some(Self::Chunk(string())),
            "reasoning_chunk" => Some(Self::Reasoning(string())),
            "stream_end" => {
                let usage = &v["metadata"]["usage"];
                let tokens = usage["total_tokens"].as_u64().or_else(|| {
                    Some(usage["prompt_tokens"].as_u64()? + usage["completion_tokens"].as_u64()?)
                });
                Some(Self::End {
                    text: data.as_str().unwrap_or_default().to_string(),
                    tokens: tokens.filter(|&n| n > 0),
                    sources: Source::parse_list(&v["metadata"]["sources"]),
                })
            }
            "tool_call" => tool(ToolKind::Call, "arguments"),
            "tool_result" => tool(ToolKind::Result, "result"),
            "tool_error" => tool(ToolKind::Error, "error"),
            "agent_intermediate_prose" => data["text"]
                .as_str()
                .filter(|t| !t.trim().is_empty())
                .map(|t| Self::Prose(t.to_string())),
            "consent_request" => {
                if data["type"] == "shell" || data["command"].is_string() {
                    Some(Self::Consent(Consent::Shell {
                        command: data["command"].as_str()?.to_string(),
                        working_dir: data["working_dir"].as_str().unwrap_or(".").to_string(),
                        risk: data["risk_level"].as_str().map(str::to_string),
                    }))
                } else {
                    Some(Self::Consent(Consent::File {
                        path: data["file_path"].as_str()?.to_string(),
                    }))
                }
            }
            "status" => Some(Self::Status(string())),
            "info" => Some(Self::Info(string())),
            "warning" => Some(Self::Warning(
                data["message"].as_str().map_or_else(string, str::to_string),
            )),
            "error" => Some(Self::Error(string())),
            "working_dir_changed" | "state_sync" => {
                let mut state = StateSync::default();
                state.merge_event(v);
                (!state.is_empty()).then_some(Self::State(state))
            }
            "provider_throttled" => Some(Self::Throttled(throttled(data))),
            "tool_group_start" => Some(Self::StepStart {
                step: data["iteration"].as_u64().unwrap_or(0),
                calls: data["count"].as_u64().unwrap_or(0),
            }),
            "tool_group_end" => Some(Self::StepEnd {
                step: data["iteration"].as_u64().unwrap_or(0),
                tools: data["tools"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|t| t.as_str().map(str::to_string))
                    .collect(),
                ok: data["all_succeeded"] != false,
            }),
            "context_injected" => Some(Self::Attached {
                source: data["source"].as_str().unwrap_or("a file").to_string(),
                language: data["language"]
                    .as_str()
                    .filter(|l| !l.is_empty())
                    .map(str::to_string),
                size: data["size"].as_u64(),
                truncated: data["truncated"] == true,
            }),
            "agent_run_complete" => {
                let mut reasons: Vec<String> = data["degradation_reasons"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r.as_str().map(str::to_string))
                    .collect();
                if data["max_iterations_reached"] == true
                    && !reasons.iter().any(|r| r == "iteration_cap")
                {
                    reasons.push("iteration_cap".into());
                }
                (!reasons.is_empty()).then_some(Self::Degraded(reasons))
            }
            // Interrupts and provider errors come as `error` or
            // `provider_throttled` too.
            "agent_run_error" => match data["reason"].as_str().unwrap_or_default() {
                "interrupted" | "provider_error" | "provider_throttled" => None,
                reason => Some(Self::Stopped(
                    data["detail"]
                        .as_str()
                        .filter(|d| !d.is_empty())
                        .unwrap_or(reason)
                        .to_string(),
                )),
            },
            "display_file" => data["filepath"]
                .as_str()
                .map(|p| Self::Display(p.to_string())),
            _ => None,
        }
    }
}

/// A `provider_throttled` payload as a line: `{status_code, provider,
/// model?, message, retry_after?}` (ppxai `engine/types.py`).
fn throttled(data: &Value) -> String {
    let provider = data["provider"]
        .as_str()
        .filter(|p| !p.is_empty())
        .unwrap_or("The provider");
    let mut line = format!("{provider} refused the request");
    if let Some(code) = data["status_code"].as_u64() {
        let why = if code == 429 {
            "rate limit"
        } else {
            "quota or access"
        };
        line.push_str(&format!(" (HTTP {code}, {why})"));
    }
    if let Some(message) = data["message"].as_str().filter(|m| !m.is_empty()) {
        line.push_str(&format!(": {message}"));
    }
    if let Some(secs) = data["retry_after"].as_f64() {
        line.push_str(&format!(". Try again in {} s", secs.ceil() as u64));
    }
    line
}

/// A 200 from `/v1/oneshot`.
#[derive(Debug, PartialEq)]
pub struct Answer {
    pub content: String,
    pub provider: String,
    pub model: String,
    pub total_tokens: Option<u64>,
    pub finish_reason: Option<String>,
    /// The web sources a retrieval-grounded answer was given, in order:
    /// the answer's `[n]` is `sources[n - 1]` (`grounding.sources`, ppxai
    /// ADR 0014, from v1.19.3). Empty when ppxai didn't search.
    pub sources: Vec<Source>,
}

/// One of an answer's sources: its `[n]` is the one with that `n`. ppxai
/// resolves Gemini's redirect links to real ones when it can, but a `url`
/// can still be a redirect, and a title can be a bare domain.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub n: usize,
    pub url: String,
    pub title: Option<String>,
}

impl Source {
    /// A turn's or a run's sources, `[{n, url, title, backend, query}]`
    /// (ppxai ADR 0019, `engine/sources.py`), in order of `n`. Rows without
    /// a URL or a positive `n` are dropped, other fields ignored.
    fn parse_list(v: &Value) -> Vec<Self> {
        let mut list: Vec<Self> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| {
                Some(Self {
                    n: usize::try_from(s["n"].as_u64()?).ok().filter(|&n| n > 0)?,
                    url: s["url"].as_str()?.to_string(),
                    title: s["title"].as_str().map(str::to_string),
                })
            })
            .collect();
        list.sort_by_key(|s| s.n);
        list
    }
}

impl Answer {
    fn parse(body: &str) -> Result<Self, String> {
        let v = json(body)?;
        let text = |key: &str| v[key].as_str().unwrap_or("?").to_string();
        Ok(Self {
            content: v["content"].as_str().unwrap_or_default().to_string(),
            provider: text("provider"),
            model: text("model"),
            total_tokens: v["usage"]["total_tokens"].as_u64(),
            finish_reason: v["finish_reason"].as_str().map(str::to_string),
            // `/v1/oneshot`'s list has no `n`: its `[n]` is `sources[n-1]`.
            sources: v["grounding"]["sources"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| Some((s["url"].as_str()?, s["title"].as_str())))
                .enumerate()
                .map(|(i, (url, title))| Source {
                    n: i + 1,
                    url: url.to_string(),
                    title: title.map(str::to_string),
                })
                .collect(),
        })
    }
}

/// A 200 from `GET /providers`.
#[derive(Debug, PartialEq)]
pub struct Providers {
    pub list: Vec<Provider>,
    /// The slot's current provider.
    pub current: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    /// Whether ppxai has a key for it. Without one, calls to it fail.
    pub has_api_key: bool,
    pub default_model: Option<String>,
}

impl Providers {
    fn parse(v: &Value) -> Result<Self, String> {
        let list = v["providers"]
            .as_array()
            .ok_or_else(|| format!("no providers list in {v}"))?
            .iter()
            .map(|p| {
                let id = p["id"]
                    .as_str()
                    .ok_or_else(|| format!("a provider without an id: {p}"))?;
                Ok(Provider {
                    id: id.to_string(),
                    name: p["name"].as_str().unwrap_or(id).to_string(),
                    has_api_key: p["has_api_key"].as_bool().unwrap_or(true),
                    default_model: p["default_model"].as_str().map(str::to_string),
                })
            })
            .collect::<Result<_, String>>()?;
        Ok(Self {
            list,
            // ppxai 1.19.5 says "" when no provider could start, as on a
            // first run with no API keys; switching to "" fails with an
            // empty reason, so it's no provider.
            current: v["current"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        })
    }
}

/// One of a provider's models, from `GET /models`.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub id: String,
    pub name: String,
}

impl Model {
    fn parse_list(v: &Value) -> Result<Vec<Self>, String> {
        v["models"]
            .as_array()
            .ok_or_else(|| format!("no models list in {v}"))?
            .iter()
            .map(|m| {
                let id = m["id"]
                    .as_str()
                    .ok_or_else(|| format!("a model without an id: {m}"))?;
                Ok(Self {
                    id: id.to_string(),
                    name: m["name"].as_str().unwrap_or(id).to_string(),
                })
            })
            .collect()
    }
}

/// A run, from `RunMetaResponse`. `session_id` and `merged_at` are pinned
/// by ppxai's fence; the rest isn't promised.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub run_id: String,
    pub status: String,
    pub task: String,
    /// "task" or "oneshot".
    pub kind: String,
    pub parent_run_id: Option<String>,
    /// The conversation the run was started from; none for a run started
    /// without a slot.
    pub session_id: Option<String>,
    /// When its result was merged into a conversation, in epoch seconds.
    pub merged_at: Option<f64>,
    pub result: Option<String>,
    pub error: Option<String>,
    /// The sources its result cites (ppxai ADR 0019), filled as the run
    /// goes.
    pub sources: Vec<Source>,
    pub provider: Option<String>,
    pub model: Option<String>,
    /// A `/task` run's granted tools.
    pub tools: Vec<String>,
    /// The directory its tools work in; none for the server's default.
    pub workdir: Option<String>,
    /// It stopped at a clean checkpoint, so `resume` may continue it.
    pub resumable: bool,
    /// What it waits for while its status is `waiting`.
    pub waiting: Option<Waiting>,
}

/// A run parked for an answer (`RunMetaResponse.waiting`).
#[derive(Clone, Debug, PartialEq)]
pub struct Waiting {
    /// "consent", or "input" once ppxai has an ask-user tool.
    pub kind: String,
    pub prompt: String,
    /// What the answer hands back to `respond`.
    pub token: String,
}

impl Waiting {
    fn parse(v: &Value) -> Option<Self> {
        Some(Self {
            kind: v["kind"].as_str().unwrap_or("consent").to_string(),
            prompt: v["prompt"].as_str().unwrap_or_default().to_string(),
            token: v["token"].as_str().filter(|t| !t.is_empty())?.to_string(),
        })
    }
}

impl Run {
    /// Whether the run has ended, one way or another (ppxai
    /// `engine/agent_runs.py`; the web app's terminal statuses).
    pub fn ended(&self) -> bool {
        matches!(
            self.status.as_str(),
            "completed"
                | "completed_pending_ack"
                | "finalized"
                | "failed"
                | "cancelled"
                | "interrupted"
        )
    }

    /// Whether it ended with a result.
    pub fn succeeded(&self) -> bool {
        matches!(
            self.status.as_str(),
            "completed" | "completed_pending_ack" | "finalized"
        )
    }

    pub(crate) fn parse(v: &Value) -> Result<Self, String> {
        let required = |key: &str| {
            v[key]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("a run without {key}: {v}"))
        };
        let optional = |key: &str| v[key].as_str().map(str::to_string);
        Ok(Self {
            run_id: required("run_id")?,
            status: required("status")?,
            task: optional("task").unwrap_or_default(),
            kind: optional("kind").unwrap_or_else(|| "task".into()),
            parent_run_id: optional("parent_run_id"),
            session_id: optional("session_id"),
            merged_at: v["merged_at"].as_f64(),
            result: optional("result"),
            error: optional("error"),
            sources: Source::parse_list(&v["sources"]),
            provider: optional("provider"),
            model: optional("model"),
            tools: v["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t.as_str().map(str::to_string))
                .collect(),
            workdir: optional("workdir"),
            resumable: v["resumable"].as_bool().unwrap_or(false),
            waiting: Waiting::parse(&v["waiting"]),
        })
    }
}

/// One of a run's events (`{seq, ts, type, level, category, data}`, ppxai
/// ADR 0003 §11a).
#[derive(Clone, Debug, PartialEq)]
pub struct RunEvent {
    pub seq: u64,
    pub kind: String,
    pub data: Value,
}

impl RunEvent {
    fn parse(v: &Value) -> Option<Self> {
        Some(Self {
            seq: v["seq"].as_u64()?,
            kind: v["type"].as_str()?.to_string(),
            data: v["data"].clone(),
        })
    }
}

/// Which runs `GET /v1/agent/runs` returns. The filters combine.
#[derive(Default)]
pub struct RunFilter<'a> {
    /// Runs started from this conversation.
    pub session: Option<&'a str>,
    /// Runs in this status, such as "waiting". ppxai answers 400 to a
    /// status it doesn't know (`RUN_STATUSES`, `engine/agent_runs.py`).
    pub status: Option<&'a str>,
    /// "task" or "oneshot".
    pub kind: Option<&'a str>,
}

impl RunFilter<'_> {
    fn path(&self) -> String {
        let query: Vec<String> = [
            ("session", self.session),
            ("status", self.status),
            ("kind", self.kind),
        ]
        .into_iter()
        .filter_map(|(key, value)| Some(format!("{key}={}", encode(value?))))
        .collect();
        if query.is_empty() {
            "/v1/agent/runs".into()
        } else {
            format!("/v1/agent/runs?{}", query.join("&"))
        }
    }
}

/// Why a merge didn't happen.
#[derive(Debug, PartialEq)]
pub enum MergeError {
    /// The result is already in a conversation: treat it as done.
    AlreadyMerged {
        merged_at: Option<f64>,
        message: String,
    },
    /// The run belongs to another conversation, which must be the active
    /// one first.
    SessionMismatch {
        run_session_id: Option<String>,
        message: String,
    },
    /// Any other refusal: collect turned off (403), an unknown run (404),
    /// no result yet (409).
    Refused { status: u16, message: String },
    /// The request didn't get an answer.
    Failed(String),
}

impl MergeError {
    /// ppxai ADR 0018: the two 409s carry an object `detail` with a
    /// `code`; every other refusal keeps a string `detail`.
    fn parse(status: u16, body: &str) -> Self {
        let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        let d = &v["detail"];
        let message = d["message"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| detail(body));
        match (status, d["code"].as_str()) {
            (409, Some("already_merged")) => Self::AlreadyMerged {
                merged_at: d["merged_at"].as_f64(),
                message,
            },
            (409, Some("session_mismatch")) => Self::SessionMismatch {
                run_session_id: d["run_session_id"].as_str().map(str::to_string),
                message,
            },
            _ => Self::Refused { status, message },
        }
    }
}

impl std::fmt::Display for MergeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyMerged { message, .. } | Self::SessionMismatch { message, .. } => {
                f.write_str(message)
            }
            Self::Refused { status, message } => write!(f, "{status}: {message}"),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

fn json(body: &str) -> Result<Value, String> {
    serde_json::from_str(body).map_err(|_| format!("not JSON: {body}"))
}

/// FastAPI's `{"detail": ...}` as text: a string as it is, an object's
/// `message`, anything else as JSON; the body itself when there's none.
pub fn detail(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| match &v["detail"] {
            Value::String(s) => Some(s.clone()),
            Value::Null => None,
            other => Some(
                other["message"]
                    .as_str()
                    .map_or_else(|| other.to_string(), str::to_string),
            ),
        })
        .unwrap_or_else(|| body.to_string())
}

/// Percent-encode everything but RFC 3986's unreserved characters, for a
/// path segment or a query value.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{
        sync::atomic::AtomicBool,
        time::{Duration, Instant},
    };

    use super::{
        Answer, ChatEvent, Client, CommandOutcome, Consent, ContextInfo, FileText, MergeError,
        Model, Provider, Providers, Roster, Run, RunFilter, SideEffect, Source, Sse, StateSync,
        ToolKind, ToolStep, detail, encode, json, resume_args, sse_line,
    };

    // The shapes below are the ones ppxai's fence pins
    // (tests/test_run_session_contract.py at 0fad3066).

    #[test]
    fn context_files_parse() {
        let files = super::ContextFiles::parse(
            &serde_json::json!({"loaded": true, "sources": [
                {"path": "/h/.ppxai/AGENTS.md", "scope": "global", "size": 1200},
                {"path": "/w/CLAUDE.md", "scope": "project", "size": 3500}, {"scope": "x"}]}),
            &serde_json::json!({"provider_hints": [["a", "b"]], "model_hints": [["c", "d"], ["e", "f"]]}),
        );
        assert_eq!(files.files.len(), 2);
        assert_eq!(files.files[1].1, "project");
        assert_eq!(files.hints, 3);
    }

    /// A restore's fields and its drained state events; the last
    /// session's pointer; the saved list.
    #[test]
    fn sessions_parse() {
        let r = super::Restored::parse(&serde_json::json!({
            "name": "s1", "restored": true, "provider": "p", "model": "m",
            "working_dir": "/w", "tools_enabled": true, "message_count": 12,
            "events": [{"type": "state_sync", "data": {"model": "m2", "model_supports_vision": true}}]}));
        assert_eq!(r.name, "s1");
        assert_eq!(r.messages, 12);
        assert_eq!(r.state.working_dir.as_deref(), Some("/w"));
        assert_eq!(r.state.tools_enabled, Some(true));
        assert_eq!(r.state.model.as_deref(), Some("m2"));
        assert_eq!(r.state.vision, Some(true));
        let last = super::LastSession::parse(
            &serde_json::json!({"name": "s1", "dirty": true, "message_count": 3}),
        );
        assert_eq!(last.map(|l| (l.messages, l.interrupted)), Some((3, true)));
        assert_eq!(super::LastSession::parse(&serde_json::Value::Null), None);
        let list = super::SavedSession::parse_list(&serde_json::json!({"sessions": [
            {"name": "a", "message_count": 2, "provider": "p", "model": "m", "saved_at": "2026-11-28T10:00:00"},
            {"message_count": 1}]}));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].saved_at.as_deref(), Some("2026-11-28T10:00:00"));
    }

    /// `GET /sessions/current/messages`: user and assistant turns, with
    /// their attachments' names; any other role is skipped.
    #[test]
    fn restored_turns_parse() {
        let turns = super::Turn::parse_list(&serde_json::json!({"name": "s", "messages": [
            {"role": "user", "text": "hi", "attachments": [{"name": "a.png", "kind": "image"}]},
            {"role": "assistant", "text": "hello"},
            {"role": "tool", "text": "x"}]}));
        assert_eq!(turns.len(), 2);
        assert!(turns[0].user);
        assert_eq!(turns[0].attachments, ["a.png"]);
        assert!(!turns[1].user);
        assert_eq!(turns[1].text, "hello");
    }

    /// `POST /complete`'s items; one without `text` is skipped.
    #[test]
    fn completions_parse() {
        let items = super::Completion::parse_list(&serde_json::json!({"items": [
            {"text": "@src/", "display": "src/", "kind": "dir", "replace_start": -3},
            {"text": "@git", "description": "git status", "kind": "context", "replace_start": -2},
            {"text": "@\"my docs/a b.md\"", "display": "a b.md", "description": "my docs\\a b.md", "kind": "file_ref"},
            {"display": "no text"}]}));
        assert_eq!(items.len(), 3);
        assert_eq!(items[2].text, "@\"my docs/a b.md\"");
        assert!(items[0].dir);
        assert_eq!(items[0].display, "src/");
        assert_eq!(items[1].display, "@git");
        assert_eq!(items[1].replace_start, -2);
    }

    #[test]
    fn a_run_reads_its_conversation_and_merge_time() {
        let v = json(
            r#"{"run_id": "r1", "task": "t", "status": "completed_pending_ack",
                "kind": "oneshot", "session_id": "session_20261102_101010",
                "merged_at": 1793612345.5, "result": "pong", "error": null,
                "created_at": 1.0, "future_field": [1, 2]}"#,
        )
        .unwrap();
        let run = Run::parse(&v).unwrap();
        assert_eq!(run.session_id.as_deref(), Some("session_20261102_101010"));
        assert_eq!(run.merged_at, Some(1793612345.5));
        assert_eq!(run.result.as_deref(), Some("pong"));
        assert_eq!(run.kind, "oneshot");
    }

    #[test]
    fn a_run_without_a_conversation_or_merge_has_none() {
        let v = json(
            r#"{"run_id": "r2", "task": "t", "status": "running",
                "session_id": null, "merged_at": null}"#,
        )
        .unwrap();
        let run = Run::parse(&v).unwrap();
        assert_eq!((run.session_id, run.merged_at), (None, None));
        // A meta from before ppxai ADR 0018 has neither field.
        let old = json(r#"{"run_id": "r3", "status": "finalized"}"#).unwrap();
        let run = Run::parse(&old).unwrap();
        assert_eq!(
            (run.session_id, run.merged_at, run.kind.as_str()),
            (None, None, "task")
        );
    }

    #[test]
    fn a_run_needs_an_id_and_a_status() {
        assert!(Run::parse(&json(r#"{"status": "running"}"#).unwrap()).is_err());
        assert!(Run::parse(&json(r#"{"run_id": "r"}"#).unwrap()).is_err());
    }

    #[test]
    fn filters_combine_into_one_query() {
        assert_eq!(RunFilter::default().path(), "/v1/agent/runs");
        let filter = RunFilter {
            session: Some("session_20261102_101010"),
            status: Some("waiting"),
            kind: None,
        };
        assert_eq!(
            filter.path(),
            "/v1/agent/runs?session=session_20261102_101010&status=waiting"
        );
        let odd = RunFilter {
            session: Some("a b&c=d"),
            ..Default::default()
        };
        assert_eq!(odd.path(), "/v1/agent/runs?session=a%20b%26c%3Dd");
    }

    #[test]
    fn the_two_merge_409s_are_told_apart_by_code() {
        let mismatch = r#"{"detail": {"code": "session_mismatch",
            "message": "Run r1 belongs to session_a; load it first.",
            "run_session_id": "session_a"}}"#;
        assert_eq!(
            MergeError::parse(409, mismatch),
            MergeError::SessionMismatch {
                run_session_id: Some("session_a".into()),
                message: "Run r1 belongs to session_a; load it first.".into(),
            }
        );
        let merged = r#"{"detail": {"code": "already_merged",
            "message": "Run r1 was already merged.", "merged_at": 1793612345.5}}"#;
        assert_eq!(
            MergeError::parse(409, merged),
            MergeError::AlreadyMerged {
                merged_at: Some(1793612345.5),
                message: "Run r1 was already merged.".into(),
            }
        );
    }

    #[test]
    fn other_merge_refusals_keep_their_string_detail() {
        assert_eq!(
            MergeError::parse(409, r#"{"detail": "Run r1 has no result to merge."}"#),
            MergeError::Refused {
                status: 409,
                message: "Run r1 has no result to merge.".into(),
            }
        );
        assert_eq!(
            MergeError::parse(404, r#"{"detail": "Unknown run: r9"}"#),
            MergeError::Refused {
                status: 404,
                message: "Unknown run: r9".into(),
            }
        );
        // A code ppxai may add later is a refusal, with its message.
        assert_eq!(
            MergeError::parse(
                409,
                r#"{"detail": {"code": "unknown_run", "message": "gone"}}"#
            ),
            MergeError::Refused {
                status: 409,
                message: "gone".into(),
            }
        );
    }

    #[test]
    fn an_answer_reads_content_model_and_tokens() {
        let body = r#"{"content": "**hi**", "finish_reason": "stop", "model": "m1",
            "provider": "p1", "usage": {"prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3}}"#;
        assert_eq!(
            Answer::parse(body).unwrap(),
            Answer {
                content: "**hi**".into(),
                provider: "p1".into(),
                model: "m1".into(),
                total_tokens: Some(3),
                finish_reason: Some("stop".into()),
                sources: Vec::new(),
            }
        );
        // Retrieval-grounded: the sources come in order, a title may be null.
        let grounded = r#"{"content": "1.100 [1][2]", "model": "m", "provider": "p",
            "grounding": {"searched": true, "backend": "gemini", "sources": [
                {"url": "https://a.example/x", "title": "a.example"},
                {"url": "https://b.example/y", "title": null}]}}"#;
        assert_eq!(
            Answer::parse(grounded).unwrap().sources,
            [
                Source {
                    n: 1,
                    url: "https://a.example/x".into(),
                    title: Some("a.example".into()),
                },
                Source {
                    n: 2,
                    url: "https://b.example/y".into(),
                    title: None,
                },
            ]
        );
        let cut = r#"{"content": "", "finish_reason": "length", "model": "m", "provider": "p", "usage": null}"#;
        let answer = Answer::parse(cut).unwrap();
        assert_eq!(
            (answer.total_tokens, answer.finish_reason.as_deref()),
            (None, Some("length"))
        );
    }

    #[test]
    fn providers_and_models_read_ids_names_and_keys() {
        let v = json(
            r#"{"providers": [
                {"id": "gemini", "name": "Gemini", "has_api_key": true,
                 "default_model": "gemini-3.8-flash", "capabilities": {"web_search": true}},
                {"id": "local", "has_api_key": false, "default_model": null}],
              "current": "gemini"}"#,
        )
        .unwrap();
        let providers = Providers::parse(&v).unwrap();
        assert_eq!(providers.current.as_deref(), Some("gemini"));
        assert_eq!(
            providers.list[1],
            Provider {
                id: "local".into(),
                name: "local".into(),
                has_api_key: false,
                default_model: None,
            }
        );
        let models = json(
            r#"{"models": [{"id": "m1", "name": "Model 1", "description": ""}, {"id": "m2"}],
              "current": "m1", "provider": "gemini"}"#,
        )
        .unwrap();
        assert_eq!(
            Model::parse_list(&models).unwrap()[1],
            Model {
                id: "m2".into(),
                name: "m2".into()
            }
        );
        assert!(Providers::parse(&json(r#"{"providers": [{"name": "x"}]}"#).unwrap()).is_err());
        // A first run with no keys: no current provider, not one named "".
        let fresh = json(r#"{"providers": [{"id": "gemini"}], "current": ""}"#).unwrap();
        assert_eq!(Providers::parse(&fresh).unwrap().current, None);
    }

    #[test]
    fn errors_show_fastapis_detail() {
        assert_eq!(
            detail(r#"{"detail": "Provider call failed: boom"}"#),
            "Provider call failed: boom"
        );
        assert_eq!(
            detail(r#"{"detail": {"code": "x", "message": "why"}}"#),
            "why"
        );
        assert_eq!(detail("plain text"), "plain text");
    }

    #[test]
    fn sse_lines_are_events_done_or_nothing() {
        assert_eq!(
            sse_line(r#"data: {"type":"stream_chunk","data":"hi"}"#),
            Some(Sse::Event(
                serde_json::json!({"type":"stream_chunk","data":"hi"})
            ))
        );
        assert_eq!(sse_line("data: [DONE]"), Some(Sse::Done));
        assert_eq!(sse_line(": keepalive"), None);
        assert_eq!(sse_line(""), None);
        assert_eq!(sse_line("data: not json"), None);
    }

    #[test]
    fn chat_events_read_what_tai_shows() {
        let parse = |v: serde_json::Value| ChatEvent::parse(&v);
        assert_eq!(
            parse(serde_json::json!({"type":"stream_start","data":{"model":"m"}})),
            Some(ChatEvent::Start {
                model: Some("m".into())
            })
        );
        assert_eq!(
            parse(serde_json::json!({"type":"stream_end","data":"all",
                "metadata":{"usage":{"prompt_tokens":3,"completion_tokens":4}}})),
            Some(ChatEvent::End {
                text: "all".into(),
                tokens: Some(7),
                sources: vec![],
            })
        );
        assert_eq!(
            parse(serde_json::json!({"type":"tool_call",
                "data":{"tool":"read_file","arguments":{"path":"a"}}})),
            Some(ChatEvent::Tool(ToolStep {
                kind: ToolKind::Call,
                tool: "read_file".into(),
                detail: "{\n  \"path\": \"a\"\n}".into(),
            }))
        );
        // ppxai engine/client.py's queued events, and the run's end.
        assert_eq!(
            parse(serde_json::json!({"type":"working_dir_changed","data":{"path":"/w"}})),
            Some(ChatEvent::State(StateSync {
                working_dir: Some("/w".into()),
                ..StateSync::default()
            }))
        );
        assert_eq!(
            parse(serde_json::json!({"type":"state_sync","data":{"agent_beat":{}}})),
            None
        );
        assert_eq!(
            parse(serde_json::json!({"type":"provider_throttled","data":{"status_code":429,
                "provider":"openrouter","model":"m","message":"slow down","retry_after":2.5}})),
            Some(ChatEvent::Throttled(
                "openrouter refused the request (HTTP 429, rate limit): slow down. Try again in 3 s"
                    .into()
            ))
        );
        assert_eq!(
            parse(
                serde_json::json!({"type":"agent_run_complete","data":{"iterations":3,
                "max_iterations_reached":true,"degradation_reasons":[]}})
            ),
            Some(ChatEvent::Degraded(vec!["iteration_cap".into()]))
        );
        assert_eq!(
            parse(
                serde_json::json!({"type":"agent_run_complete","data":{"iterations":1,
                "degradation_reasons":[]}})
            ),
            None
        );
        assert_eq!(
            parse(
                serde_json::json!({"type":"agent_run_error","data":{"reason":"zombie",
                "detail":"Circuit breaker tripped at 5 consecutive failures on tool 'x'."}})
            ),
            Some(ChatEvent::Stopped(
                "Circuit breaker tripped at 5 consecutive failures on tool 'x'.".into()
            ))
        );
        assert_eq!(
            parse(serde_json::json!({"type":"agent_run_error","data":{"reason":"interrupted"}})),
            None
        );
        // ppxai engine/chat.py, after the display_file tool.
        assert_eq!(
            parse(serde_json::json!({"type":"display_file",
                "data":{"filepath":"/r/a.png"}})),
            Some(ChatEvent::Display("/r/a.png".into()))
        );
        assert_eq!(
            parse(serde_json::json!({"type":"consent_request",
                "data":{"command":"rm x","working_dir":"/w","risk_level":"dangerous","type":"shell"}})),
            Some(ChatEvent::Consent(Consent::Shell {
                command: "rm x".into(),
                working_dir: "/w".into(),
                risk: Some("dangerous".into()),
            }))
        );
        assert_eq!(
            parse(serde_json::json!({"type":"consent_request","data":{"file_path":"/w/a.rs"}})),
            Some(ChatEvent::Consent(Consent::File {
                path: "/w/a.rs".into()
            }))
        );
        assert_eq!(
            parse(serde_json::json!({"type":"warning","data":{"message":"careful"}})),
            Some(ChatEvent::Warning("careful".into()))
        );
        assert_eq!(
            parse(serde_json::json!({"type":"agent_intermediate_prose",
                "data":{"text":"Checking the config next.","iteration":1}})),
            Some(ChatEvent::Prose("Checking the config next.".into()))
        );
        assert_eq!(
            parse(serde_json::json!({"type":"agent_intermediate_prose","data":{"text":" "}})),
            None
        );
        // The tool loop's steps and attached files (ppxai engine/chat.py,
        // engine/client.py).
        assert_eq!(
            parse(serde_json::json!({"type":"tool_group_start","data":{"iteration":2,"count":3}})),
            Some(ChatEvent::StepStart { step: 2, calls: 3 })
        );
        assert_eq!(
            parse(
                serde_json::json!({"type":"tool_group_end","data":{"iteration":2,"count":2,
                "all_succeeded":false,"tools":["read_file","shell"]}})
            ),
            Some(ChatEvent::StepEnd {
                step: 2,
                tools: vec!["read_file".into(), "shell".into()],
                ok: false
            })
        );
        assert_eq!(
            parse(
                serde_json::json!({"type":"context_injected","data":{"source":"@src/a.rs",
                "language":"rust","truncated":true,"size":1200}})
            ),
            Some(ChatEvent::Attached {
                source: "@src/a.rs".into(),
                language: Some("rust".into()),
                size: Some(1200),
                truncated: true
            })
        );
        assert_eq!(
            parse(serde_json::json!({"type":"state_sync","data":{}})),
            None
        );
        assert_eq!(parse(serde_json::json!({"data":"no type"})), None);
    }

    #[test]
    fn the_roster_resolves_names_and_aliases() {
        let roster = Roster::parse(&serde_json::json!({"version": 1, "commands": [
            {"name":"clear","aliases":["c"],"description":"Clear","usage":"/clear",
             "hidden":false,"dispatch":"server","client_action":null,"subcommands":[]},
            {"name":"token","aliases":[],"description":"Token","usage":"/token",
             "hidden":false,"dispatch":"client","client_action":"token.manage",
             "subcommands":[{"name":"set","sensitive":true},{"name":"status","sensitive":false}]},
        ]}))
        .unwrap();
        assert_eq!(roster.resolve("C").map(|c| c.name.as_str()), Some("clear"));
        let token = roster.resolve("token").unwrap();
        assert!(token.client_dispatch);
        assert_eq!(token.client_action.as_deref(), Some("token.manage"));
        assert_eq!(token.sensitive, ["set"]);
        assert_eq!(token.subcommands, ["set", "status"]);
        assert!(roster.resolve("nosuch").is_none());
    }

    #[test]
    fn prompts_parse_as_ppxai_checks_them() {
        let effects = |list: serde_json::Value| {
            CommandOutcome::parse(&serde_json::json!({"result": {}, "side_effects": list})).effects
        };
        assert_eq!(
            effects(serde_json::json!([
                {"kind":"prompt_quick_pick","title":"3 files match","command_to_resume":" show ",
                 "items":[{"label":"a.txt","value":"/w/a.txt"},{"value":"/w/b.txt"},
                          {"label":"no value"},"junk"]},
                {"kind":"prompt_text","title":"Too vague","question":"What should it do?",
                 "command_to_resume":"auto","original_args":"fix it","placeholder":"e.g. x"},
                {"kind":"prompt_text","question":"Which?","command_to_resume":"edit"}
            ])),
            vec![
                SideEffect::Pick {
                    title: "3 files match".into(),
                    command: "show".into(),
                    items: vec![
                        ("a.txt".into(), "/w/a.txt".into()),
                        ("/w/b.txt".into(), "/w/b.txt".into()),
                    ],
                },
                SideEffect::Ask {
                    heading: "Too vague".into(),
                    question: Some("What should it do?".into()),
                    command: "auto".into(),
                    original: "fix it".into(),
                    placeholder: "e.g. x".into(),
                },
                SideEffect::Ask {
                    heading: "Which?".into(),
                    question: None,
                    command: "edit".into(),
                    original: String::new(),
                    placeholder: String::new(),
                },
            ]
        );
        // What can't resume is left out: no command, a blank one, no items.
        assert!(
            effects(serde_json::json!([
                {"kind":"prompt_quick_pick","items":[{"value":"a"}]},
                {"kind":"prompt_quick_pick","command_to_resume":"show","items":[]},
                {"kind":"prompt_quick_pick","command_to_resume":"show","items":[{"label":"x"}]},
                {"kind":"prompt_text","command_to_resume":"  ","question":"q"}
            ]))
            .is_empty()
        );
        assert_eq!(resume_args("fix it", " add tests "), "fix it — add tests");
        assert_eq!(resume_args("", "add tests"), "add tests");
        assert_eq!(resume_args(" fix it ", "  "), "fix it");
    }

    #[test]
    fn state_carries_runs_attachments_and_toggles() {
        let state = super::StateSync::from_fields(&serde_json::json!({
            "tools_verbose": true, "debug_log": false,
            "background_agents": [{"run_id": "r1", "status": "running", "task": "fix it", "owner": "o"}],
            "context_attachments": [{"name": "a.png", "kind": "image", "media_type": "image/png", "file_id": "f1"}]}));
        assert_eq!(state.tools_verbose, Some(true));
        assert_eq!(state.debug_log, Some(false));
        assert_eq!(state.background.as_ref().unwrap()[0].task, "fix it");
        assert_eq!(state.attachments.as_ref().unwrap()[0].file_id, "f1");
        // Not reported: unknown, not empty.
        assert_eq!(
            super::StateSync::from_fields(&serde_json::json!({})).background,
            None
        );
        assert_eq!(super::url_encoded("a b/c"), "a%20b%2Fc");
    }

    #[test]
    fn usage_reads_as_the_web_badge() {
        let usage = super::Usage::parse(&serde_json::json!({"prompt_tokens":1200,
            "completion_tokens":512,"estimated_cost":0.00451}));
        assert_eq!(usage.label(), "1.2K↓/512↑ $0.0045");
        let cached = super::Usage::parse(&serde_json::json!({"prompt_tokens":800,
            "completion_tokens":40,"cache_read_input_tokens":3000,
            "cache_creation_input_tokens":200}));
        assert_eq!(cached.label(), "4.0K↓ (3.2K cached)/40↑");
        assert_eq!(super::Usage::parse(&serde_json::json!({})).label(), "0↓/0↑");
    }

    #[test]
    fn context_info_reads_as_the_web_badge() {
        let info = ContextInfo::parse(&serde_json::json!({"estimated_tokens":15234,
            "context_limit":128000,"usage_percent":11.9,"injected_contexts":[{},{}],
            "session_id":"s"}));
        assert_eq!(info.label(), "Context 12% (15K/128K)");
        assert_eq!(info.attached, 2);
        let empty = ContextInfo::parse(&serde_json::json!({}));
        assert_eq!(empty.label(), "Context 0% (0/128K)");
    }

    #[test]
    fn a_file_view_carries_its_text() {
        let shown = CommandOutcome::parse(&serde_json::json!({
            "result": {"type":"FileViewResult","status":"success",
                "message":"Displaying a.py (0.1 KB, 2 lines)","filepath":"/w/a.py",
                "content":"x = 1\n","language":"python","read_only":true},
            "side_effects": [{"kind":"open_viewer","filepath":"/w/a.py"}]}));
        assert_eq!(
            shown.file,
            Some(FileText {
                path: "/w/a.py".into(),
                text: "x = 1\n".into(),
                language: Some("python".into()),
            })
        );
        assert_eq!(shown.effects, vec![SideEffect::View("/w/a.py".into())]);
        assert_eq!(shown.markdown, "**Displaying a.py (0.1 KB, 2 lines)**");
        // Other results carry no file.
        let other = CommandOutcome::parse(&serde_json::json!({
            "result": {"type":"NotificationResult","message":"m","filepath":"/w/a"}}));
        assert_eq!(other.file, None);
    }

    #[test]
    fn command_results_render_as_markdown() {
        let outcome = |v: serde_json::Value| CommandOutcome::parse(&v);
        let table = outcome(
            serde_json::json!({"ok": true, "result": {"type":"CompositeResult",
            "message":"", "results":[{"type":"TableResult","status":"success","message":"Usage",
            "columns":["Model","In"],"rows":[["a|b", 3]]}]}}),
        );
        assert_eq!(
            table.markdown,
            "**Usage**\n\n| Model | In |\n|---|---|\n| a\\|b | 3 |\n"
        );
        let pairs = outcome(serde_json::json!({"result": {"type":"KeyValueResult",
            "status":"success","message":"Status","pairs":{"Tools":"disabled"}}}));
        assert_eq!(pairs.markdown, "**Status**\n\n- **Tools:** disabled");
        let tools = outcome(serde_json::json!({"ok": true,
            "result": {"type":"ConfirmationResult","status":"success","message":"Tools enabled!"},
            "events": [{"type":"state_sync","data":{"tools_enabled":true}}]}));
        assert_eq!(tools.state.tools_enabled, Some(true));
        assert_eq!(tools.markdown, "**Tools enabled!**");
        // The envelope's state changes and side effects (ppxai
        // commands/results.py); unknown kinds are left out.
        let effects = outcome(serde_json::json!({"result": {"type":"NotificationResult",
            "status":"success","message":"Opening terminal"},
            "events": [{"type":"state_sync","data":{"model":"m1","provider":"p"}},
                {"type":"state_sync","data":{"model":"m2","model_supports_vision":false}},
                {"type":"working_dir_changed","data":{"path":"/w"}}],
            "side_effects": [{"kind":"open_terminal","cwd":"/w"},
                {"kind":"run_shell","command":"ls -la","cwd":"","name":"build"},
                {"kind":"refresh_command_roster","version":3},
                {"kind":"copy_to_clipboard","text":"t"},
                {"kind":"notify","level":"warn","message":"careful"},
                {"kind":"set_theme","name":"nord"},
                {"kind":"set_theme"},
                {"kind":"show_image","filepath":"/w/a.png"},
                {"kind":"open_editor","filepath":"/w/a.rs","line":12},
                {"kind":"open_editor","line":3}]}));
        assert_eq!(
            effects.state,
            StateSync {
                working_dir: Some("/w".into()),
                tools_enabled: None,
                provider: Some("p".into()),
                model: Some("m2".into()),
                vision: Some(false),
                ..StateSync::default()
            }
        );
        assert_eq!(
            effects.effects,
            vec![
                SideEffect::Terminal {
                    cwd: Some("/w".into()),
                    command: None,
                    name: None
                },
                SideEffect::Terminal {
                    cwd: None,
                    command: Some("ls -la".into()),
                    name: Some("build".into())
                },
                SideEffect::RefreshRoster,
                SideEffect::Copy("t".into()),
                SideEffect::Notify {
                    message: "Warning: careful".into(),
                    error: false
                },
                SideEffect::Theme("nord".into()),
                SideEffect::ShowImage("/w/a.png".into()),
                SideEffect::Edit {
                    path: "/w/a.rs".into(),
                    line: Some(12),
                    column: None
                },
            ]
        );
        let md = outcome(serde_json::json!({"result": {"type":"MarkdownResult",
            "status":"error","message":"x","content":"## Help"}}));
        assert!(md.error);
        assert_eq!(md.markdown, "## Help");
        let tree = outcome(serde_json::json!({"result": {"type":"DirectoryTreeResult",
            "message":"1 file","root":{"label":"d/","children":[{"label":"f","children":[]}]}}}));
        assert_eq!(tree.markdown, "```text\nd/\n  f\n```\n\n**1 file**");
        // /show of a JSON file (ppxai commands/display.py, _dict_to_tree).
        let data = outcome(serde_json::json!({"result": {"type":"TreeResult",
            "message":"Displaying d.json (0.0 KB)","root":{"label":"d.json","children":[
                {"label":"name: tai","children":[]},
                {"label":"tags (2 items)","children":[{"label":"[0]: a","children":[]},
                    {"label":"[1]: b","children":[]}]}]}}}));
        assert_eq!(
            data.markdown,
            "```text\nd.json\n  name: tai\n  tags (2 items)\n    [0]: a\n    [1]: b\n```\n\n\
             **Displaying d.json (0.0 KB)**"
        );
    }

    #[test]
    fn encoding_keeps_only_unreserved_characters() {
        assert_eq!(encode("session_2026-11.02~x"), "session_2026-11.02~x");
        assert_eq!(encode("a/b?c"), "a%2Fb%3Fc");
        assert_eq!(encode("é"), "%C3%A9");
    }

    /// ppxai ADR 0018 against a real server: run it with
    /// `scripts/cargo.sh test --features gui --bin tai-gui -- --ignored contract`.
    /// It needs a ppxai-server with `--owned`, ADR 0018 and unique
    /// conversation names (feature/v1.19.5 at bac85e6e, "fix(session): two
    /// conversations started in the same second get distinct names", or
    /// later; `TAI_PPXAI_SERVER` picks it). It last passed against the
    /// released 1.19.8 (Windows, Intel macOS and Linux, 2026-12-26). It
    /// needs a provider that answers, and `execution.collect` not set to
    /// "no". It starts one tool-free run.
    #[test]
    #[ignore = "starts ppxai-server and calls a model"]
    fn contract_against_a_live_server() {
        let engine = crate::engine::Engine::start(eframe::egui::Context::default());
        let deadline = Instant::now() + Duration::from_secs(180);
        let link = loop {
            match &*engine.state.lock().unwrap() {
                crate::engine::State::Ready(link) => break link.clone(),
                crate::engine::State::Failed(why) => panic!("the engine didn't start: {why}"),
                crate::engine::State::Starting(_) => {}
            }
            assert!(Instant::now() < deadline, "the engine didn't start in time");
            std::thread::sleep(Duration::from_millis(200));
        };

        let a = Client::new(&link).unwrap();
        let b = Client::new(&link).unwrap();
        // Back to back, in one second: before bac85e6e they shared a name.
        let conv_a = a.conversation().unwrap();
        let conv_b = b.conversation().unwrap();
        assert_ne!(conv_a, conv_b, "two slots share a conversation");

        let answer = a
            .oneshot("Reply with the single word: pong", None, None)
            .unwrap();
        assert!(
            !answer.content.is_empty(),
            "an empty one-shot answer: {answer:?}"
        );

        // The picker's calls: the provider that just answered is listed,
        // its models list, and a one-shot naming both is answered by them.
        let providers = b.providers().unwrap();
        let provider = providers
            .list
            .iter()
            .find(|p| p.id == answer.provider)
            .unwrap_or_else(|| panic!("{} isn't in {providers:?}", answer.provider));
        let (models, _) = b.models(&provider.id).unwrap();
        assert!(!models.is_empty(), "{} lists no models", provider.id);
        let model = provider
            .default_model
            .clone()
            .unwrap_or_else(|| models[0].id.clone());
        let chosen = b
            .oneshot(
                "Reply with the single word: pong",
                Some(&provider.id),
                Some(&model),
            )
            .unwrap();
        assert_eq!(chosen.provider, provider.id);

        // The conversation, on a slot of its own: `/clear` there can't
        // touch the run checks' conversation below.
        let c = Client::new(&link).unwrap();
        let stop = AtomicBool::new(false);
        let mut events = Vec::new();
        c.chat(
            "Remember the word kiwi. Reply with the single word: ok",
            &[],
            &stop,
            |e| events.push(e),
        )
        .unwrap();
        assert!(
            events.iter().any(|e| matches!(e, ChatEvent::Start { .. }))
                && events.iter().any(|e| matches!(e, ChatEvent::End { .. })),
            "a chat stream without start and end: {events:?}"
        );
        let mut recalled = String::new();
        c.chat(
            "Which word did I ask you to remember? Reply with that word only.",
            &[],
            &stop,
            |e| {
                if let ChatEvent::End { text, .. } = e {
                    recalled = text;
                }
            },
        )
        .unwrap();
        assert!(
            recalled.to_lowercase().contains("kiwi"),
            "the slot kept no history: {recalled:?}"
        );
        // A prompt right after an interrupted answer waits for it instead
        // of failing. /chat used to name the provider, and ppxai refused
        // that switch with a 500 while the first answer still ran.
        let early = std::thread::scope(|scope| {
            let first = scope.spawn(|| {
                c.chat(
                    "Write a 1500-word essay on the history of terminal emulators.",
                    &[],
                    &stop,
                    |_| {},
                )
            });
            std::thread::sleep(Duration::from_secs(2));
            c.interrupt().unwrap();
            let mut next = Vec::new();
            let second = c.chat(
                "Reply with the single word: ok",
                &[],
                &AtomicBool::new(false),
                |e| next.push(e),
            );
            (first.join().unwrap(), second, next)
        });
        assert!(early.0.is_ok(), "the interrupted chat: {:?}", early.0);
        assert!(
            early.1.is_ok(),
            "the chat after an interrupt: {:?}",
            early.1
        );
        assert!(
            early.2.iter().any(|e| matches!(e, ChatEvent::End { .. })),
            "the chat after an interrupt didn't end: {:?}",
            early.2
        );
        let current = c.providers().unwrap().current.unwrap();
        let provider = c
            .providers()
            .unwrap()
            .list
            .into_iter()
            .find(|p| p.id == current)
            .unwrap();
        if let Some(model) = provider.default_model {
            c.set_model(&model).unwrap();
        }

        assert!(!c.tools().unwrap(), "a new slot starts with tools on");
        assert!(c.set_tools(true).unwrap());
        assert!(!c.set_tools(false).unwrap());
        c.interrupt().unwrap();
        let unasked = Consent::File {
            path: "/no/such/request".into(),
        };
        assert!(c.consent(&unasked, "n").is_err_and(|e| e.contains("404")));

        // The command roster and the routes tai-gui's dispatch relies on.
        let roster = c.commands().unwrap();
        let run = roster.resolve("run").expect("no /run in the roster");
        assert!(run.client_dispatch);
        assert_eq!(run.client_action.as_deref(), Some("run.controller"));
        let clear = roster
            .resolve("c")
            .expect("no /clear alias c in the roster");
        assert_eq!(clear.name, "clear");
        assert!(!clear.client_dispatch);
        assert!(
            roster
                .commands
                .iter()
                .any(|c| c.client_action.as_deref() == Some("coding.stream")),
            "no coding.stream commands in the roster"
        );
        assert!(c.command("clear", "").unwrap().ok);
        let enabled = c.command("tools", "enable").unwrap();
        assert_eq!(enabled.state.tools_enabled, Some(true));
        assert!(c.tools().unwrap());
        c.set_tools(false).unwrap();
        assert!(!c.command("status", "").unwrap().markdown.is_empty());
        assert!(
            c.command("nosuch", "")
                .is_err_and(|e| e.contains("Unknown command"))
        );

        let id = a
            .start_run("Reply with the single word: pong", None, None)
            .unwrap();
        let run = loop {
            let run = a.run(&id).unwrap();
            if !matches!(run.status.as_str(), "pending" | "running" | "waiting") {
                break run;
            }
            assert!(Instant::now() < deadline, "run {id} still {}", run.status);
            std::thread::sleep(Duration::from_millis(500));
        };
        assert!(
            run.result.is_some(),
            "run {id} ended {}: {:?}",
            run.status,
            run.error
        );
        assert_eq!(run.session_id.as_deref(), Some(conv_a.as_str()));
        assert_eq!(run.merged_at, None);
        assert!(
            run.ended() && run.succeeded(),
            "run {id} ended {}",
            run.status
        );
        // ADR 0019: an ungrounded run cites nothing, and says so with [].
        assert!(run.sources.is_empty(), "{:?}", run.sources);

        // Its events, in order; `since` replays only the later ones.
        let events = a.run_events(&id, 0).unwrap();
        assert!(!events.is_empty(), "run {id} has no events");
        assert!(events.windows(2).all(|w| w[0].seq < w[1].seq));
        let first = events[0].seq;
        assert!(
            a.run_events(&id, first)
                .unwrap()
                .iter()
                .all(|e| e.seq > first)
        );
        let collect = a.collect_mode().unwrap();
        assert!(
            ["auto", "yes", "no"].contains(&collect.as_str()),
            "{collect}"
        );
        // Acking a held result finalizes it, and acking it again is fine
        // (idempotent, `routes/agent_v1.py` `ack_agent_run`).
        if run.status == "completed_pending_ack" {
            a.ack_run(&id).unwrap();
            assert_eq!(a.run(&id).unwrap().status, "finalized");
            a.ack_run(&id).unwrap();
        }

        let ids = |filter: RunFilter| -> Vec<String> {
            a.runs(&filter)
                .unwrap()
                .into_iter()
                .map(|r| r.run_id)
                .collect()
        };
        assert!(
            ids(RunFilter {
                session: Some(&conv_a),
                ..Default::default()
            })
            .contains(&id)
        );
        assert!(
            !ids(RunFilter {
                session: Some(&conv_b),
                ..Default::default()
            })
            .contains(&id)
        );
        assert!(
            !ids(RunFilter {
                session: Some(&conv_a),
                status: Some("waiting"),
                kind: None,
            })
            .contains(&id)
        );
        let bogus = a.runs(&RunFilter {
            status: Some("no-such-status"),
            ..Default::default()
        });
        assert!(bogus.is_err_and(|e| e.contains("400")));

        match b.merge(&id) {
            Err(MergeError::SessionMismatch { run_session_id, .. }) => {
                assert_eq!(run_session_id.as_deref(), Some(conv_a.as_str()));
            }
            other => panic!("merging from another conversation gave {other:?}"),
        }
        a.merge(&id).unwrap();
        assert!(a.run(&id).unwrap().merged_at.is_some());
        assert!(matches!(
            a.merge(&id),
            Err(MergeError::AlreadyMerged {
                merged_at: Some(_),
                ..
            })
        ));
        // The run pane's Collect: a result merged before counts as done.
        if collect != "no" {
            crate::runs::collect_run(&a, &id).unwrap();
        }

        // `/task`: a run with a tool grant, in a working dir of its own.
        // ppxai's tier is off by default (`execution.task.enabled`); say so
        // rather than fail on it.
        assert!(a.working_dir().is_ok());
        let dir = std::env::temp_dir().join(format!("tai-contract-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("name.txt"), "tai-contract-marker\n").unwrap();
        // macOS's temp dir is behind a symlink, which ppxai may resolve.
        let dir = dir.canonicalize().unwrap();
        let workdir = dir.to_string_lossy().into_owned();
        // The slot's working directory: set, read back, and refused for a
        // path that isn't a directory.
        assert_eq!(a.set_working_dir(&workdir).unwrap(), workdir);
        assert_eq!(a.working_dir().unwrap().as_deref(), Some(workdir.as_str()));
        assert!(
            a.set_working_dir(&dir.join("name.txt").to_string_lossy())
                .is_err_and(|e| e.starts_with("400"))
        );
        let launch = |line: &str| {
            let args = crate::grammar::TaskArgs::parse(line);
            assert!(args.errors.is_empty(), "{:?}", args.errors);
            a.start_task(&args.body(None, None, Some(&workdir)))
        };
        match launch("\"Use read_file to read name.txt and reply with its contents only.\"") {
            Err(why) => assert!(why.starts_with("4"), "no grant gave {why}"),
            Ok(id) => panic!("a /task run without a grant started: {id}"),
        }
        let started = launch(
            "\"Use read_file to read name.txt and reply with its contents only.\" \
             --tools read_file --budget iters=5",
        );
        match started {
            Err(why) if why.starts_with("403") => {
                eprintln!("skipping /task: the tier is off: {why}");
            }
            Err(why) => panic!("/task didn't start: {why}"),
            Ok(id) => {
                let run = loop {
                    let run = a.run(&id).unwrap();
                    if run.ended() {
                        break run;
                    }
                    assert!(Instant::now() < deadline, "task {id} still {}", run.status);
                    std::thread::sleep(Duration::from_millis(500));
                };
                assert_eq!(run.kind, "task");
                assert_eq!(run.tools, ["read_file"]);
                assert_eq!(run.workdir.as_deref(), Some(workdir.as_str()));
                assert_eq!(run.session_id.as_deref(), Some(conv_a.as_str()));
                assert!(
                    run.succeeded(),
                    "task {id} ended {}: {:?}",
                    run.status,
                    run.error
                );
                assert!(
                    run.result
                        .as_deref()
                        .is_some_and(|r| r.contains("tai-contract-marker")),
                    "task {id} answered {:?}",
                    run.result
                );
                let events = a.run_events(&id, 0).unwrap();
                assert!(events.iter().any(|e| e.kind == "tool_call"), "{events:?}");
                // A run that isn't parked takes no answer, and a finished one
                // doesn't resume.
                assert!(
                    a.respond_run(&id, "bogus", Some(true), None)
                        .is_err_and(|e| e.starts_with("409"))
                );
                assert!(a.resume_run(&id).is_err_and(|e| e.starts_with("409")));
                if collect != "no" {
                    crate::runs::collect_run(&a, &id).unwrap();
                }
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
