//! MCP server: persisted configuration, listener lifecycle, connected clients
//! and the bridge to the frontend. See `protocol` for the tools.

mod protocol;
mod server;
#[cfg(test)]
mod tests;
mod tools;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::oneshot;

use protocol::{Permissions, ToolError};

const DEFAULT_PORT: u16 = 47821;
const TOKEN_LEN: usize = 64;
const CONNECTED_MS: u64 = 5 * 60 * 1000;
const EMIT_EVERY: Duration = Duration::from_secs(2);
const NO_ANSWER: &str = "The ScrcpyGUI window did not answer";

// ---- configuration ----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Config {
    enabled: bool,
    port: u16,
    token: String,
    allow_destructive: bool,
    allow_physical: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { enabled: false, port: DEFAULT_PORT, token: String::new(), allow_destructive: false, allow_physical: false }
    }
}

fn new_token() -> String {
    let mut bytes = [0u8; TOKEN_LEN / 2];
    getrandom::fill(&mut bytes).expect("the system random number generator failed");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A missing or corrupt file gives the defaults; the flag says it needs saving.
fn load_config(path: &Path) -> (Config, bool) {
    let stored = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Config>(&b).ok());
    let mut changed = stored.is_none();
    let mut config = stored.unwrap_or_default();
    if config.token.len() != TOKEN_LEN {
        config.token = new_token();
        changed = true;
    }
    if config.port < 1024 {
        config.port = DEFAULT_PORT;
        changed = true;
    }
    (config, changed)
}

fn save_config(path: &Path, config: &Config) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("json.tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600); // it holds the token
    std::io::Write::write_all(&mut options.open(&temp)?, &serde_json::to_vec_pretty(config)?)?;
    std::fs::rename(&temp, path)
}

// ---- state ----

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Client {
    name: String,
    version: Option<String>,
    last_seen: u64,
    requests: u64,
    /// Requests after `initialize` carry only this.
    #[serde(skip)]
    user_agent: String,
}

/// Records a request; true when a client appeared or its shown name or version changed.
fn record(clients: &mut Vec<Client>, user_agent: &str, info: Option<(String, Option<String>)>, now: u64) -> bool {
    clients.retain(|c| now.saturating_sub(c.last_seen) < CONNECTED_MS);
    let short = |s: &str| s.chars().take(100).collect::<String>();
    let user_agent = short(user_agent);
    let info = info.map(|(name, version)| (short(&name), version.map(|v| short(&v))));
    let found = match &info {
        Some((name, _)) => clients
            .iter()
            .position(|c| c.name == *name || (c.user_agent == user_agent && c.name == user_agent)),
        None => clients
            .iter()
            .enumerate()
            .filter(|(_, c)| c.user_agent == user_agent)
            .max_by_key(|(_, c)| c.last_seen)
            .map(|(i, _)| i),
    };
    let new = found.is_none();
    let index = found.unwrap_or_else(|| {
        if clients.len() >= 32 {
            clients.remove(0);
        }
        let name = if user_agent.is_empty() { "unknown".to_string() } else { user_agent.clone() };
        clients.push(Client { name, version: None, last_seen: now, requests: 0, user_agent: user_agent.clone() });
        clients.len() - 1
    });
    let client = &mut clients[index];
    let shown = (client.name.clone(), client.version.clone());
    if let Some((name, version)) = info {
        client.name = name;
        client.version = version;
        client.user_agent = user_agent;
    }
    client.last_seen = now;
    client.requests += 1;
    new || shown != (client.name.clone(), client.version.clone())
}

struct Inner {
    config: Config,
    /// Dropping it stops the listener.
    server: Option<oneshot::Sender<()>>,
    error: Option<String>,
    clients: Vec<Client>,
    emitted: Option<Instant>,
}

pub struct McpState {
    path: Option<PathBuf>,
    inner: Mutex<Inner>,
    ui: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    next_ui_id: AtomicU64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStatus {
    enabled: bool,
    running: bool,
    port: u16,
    url: String,
    token: String,
    allow_destructive: bool,
    allow_physical: bool,
    clients: Vec<Client>,
    error: Option<String>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn status(app: &AppHandle) -> McpStatus {
    let state = app.state::<McpState>();
    let inner = state.inner.lock().unwrap();
    let now = now_ms();
    McpStatus {
        enabled: inner.config.enabled,
        running: inner.server.is_some(),
        port: inner.config.port,
        url: format!("http://127.0.0.1:{}/mcp", inner.config.port),
        token: inner.config.token.clone(),
        allow_destructive: inner.config.allow_destructive,
        allow_physical: inner.config.allow_physical,
        clients: inner.clients.iter().filter(|c| now.saturating_sub(c.last_seen) < CONNECTED_MS).cloned().collect(),
        error: inner.error.clone(),
    }
}

/// The status for agents: everything but the token.
fn public_status(app: &AppHandle) -> Value {
    let mut value = serde_json::to_value(status(app)).unwrap_or_else(|_| json!({}));
    if let Some(map) = value.as_object_mut() {
        map.remove("token");
    }
    value
}

fn emit_status(app: &AppHandle) {
    let _ = app.emit("mcp-status", status(app));
}

fn permissions(app: &AppHandle) -> Permissions {
    let state = app.state::<McpState>();
    let inner = state.inner.lock().unwrap();
    Permissions { destructive: inner.config.allow_destructive, physical: inner.config.allow_physical }
}

// ---- server lifecycle ----

struct AppBackend(AppHandle);

impl server::Backend for AppBackend {
    fn token(&self) -> String {
        self.0.state::<McpState>().inner.lock().unwrap().config.token.clone()
    }

    fn seen(&self, user_agent: &str, info: Option<(String, Option<String>)>) {
        let emit = {
            let state = self.0.state::<McpState>();
            let mut inner = state.inner.lock().unwrap();
            let new = record(&mut inner.clients, user_agent, info, now_ms());
            let emit = new || inner.emitted.is_none_or(|at| at.elapsed() >= EMIT_EVERY);
            if emit {
                inner.emitted = Some(Instant::now());
            }
            emit
        };
        if emit {
            emit_status(&self.0);
        }
    }

    async fn call(&self, name: String, arguments: Value) -> Value {
        tools::call(&self.0, &name, arguments).await
    }
}

/// Starts or stops the listener to match the configuration. A failure is kept
/// for the status and leaves `enabled` as the user set it.
fn apply(app: &AppHandle) {
    let state = app.state::<McpState>();
    let mut inner = state.inner.lock().unwrap();
    inner.server = None;
    inner.error = None;
    inner.clients.clear();
    if !inner.config.enabled {
        return;
    }
    let port = inner.config.port;
    let listener = std::net::TcpListener::bind(("127.0.0.1", port))
        .and_then(|l| l.set_nonblocking(true).map(|()| l));
    let listener = match listener {
        Ok(listener) => listener,
        Err(e) => {
            inner.error = Some(format!("Could not listen on 127.0.0.1:{port}: {e}"));
            return;
        }
    };
    let (stop, stopped) = oneshot::channel::<()>();
    inner.server = Some(stop);
    let router = server::router(Arc::new(AppBackend(app.clone())), port);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let served = async {
            let listener = tokio::net::TcpListener::from_std(listener)?;
            axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await
        };
        if let Err(e) = served.await {
            {
                let state = app.state::<McpState>();
                let mut inner = state.inner.lock().unwrap();
                inner.server = None;
                inner.error = Some(format!("The MCP server stopped: {e}"));
            }
            emit_status(&app);
        }
    });
}

/// Call from the app's `setup`.
pub fn init(app: &AppHandle) {
    let path = app.path().app_local_data_dir().ok().map(|d| d.join("mcp.json"));
    let (config, unsaved) = match &path {
        Some(path) => load_config(path),
        None => (Config { token: new_token(), ..Config::default() }, false),
    };
    if unsaved {
        if let Some(Err(e)) = path.as_ref().map(|p| save_config(p, &config)) {
            eprintln!("[mcp] failed to save mcp.json: {e}");
        }
    }
    app.manage(McpState {
        path,
        inner: Mutex::new(Inner { config, server: None, error: None, clients: Vec::new(), emitted: None }),
        ui: Mutex::new(HashMap::new()),
        next_ui_id: AtomicU64::new(1),
    });
    apply(app);
}

/// Saves and adopts a changed configuration; true when the listener must be rebuilt.
fn update(app: &AppHandle, change: impl FnOnce(&mut Config)) -> Result<bool, String> {
    let state = app.state::<McpState>();
    let mut inner = state.inner.lock().unwrap();
    let mut config = inner.config.clone();
    change(&mut config);
    let path = state.path.as_ref().ok_or("No folder to store the MCP settings in")?;
    save_config(path, &config).map_err(|e| format!("Failed to save the MCP settings: {e}"))?;
    let restart = config.enabled != inner.config.enabled
        || config.port != inner.config.port
        || (config.enabled && inner.server.is_none());
    inner.config = config;
    Ok(restart)
}

// ---- Tauri commands ----

#[tauri::command]
pub fn mcp_status(app: AppHandle) -> McpStatus {
    status(&app)
}

#[tauri::command]
pub async fn mcp_configure(
    app: AppHandle,
    enabled: Option<bool>,
    port: Option<u16>,
    allow_destructive: Option<bool>,
    allow_physical: Option<bool>,
) -> Result<McpStatus, String> {
    if port.is_some_and(|p| p < 1024) {
        return Err("The port must be between 1024 and 65535".into());
    }
    let restart = update(&app, |config| {
        config.enabled = enabled.unwrap_or(config.enabled);
        config.port = port.unwrap_or(config.port);
        config.allow_destructive = allow_destructive.unwrap_or(config.allow_destructive);
        config.allow_physical = allow_physical.unwrap_or(config.allow_physical);
    })?;
    if restart {
        apply(&app);
    }
    emit_status(&app);
    Ok(status(&app))
}

#[tauri::command]
pub async fn mcp_regenerate_token(app: AppHandle) -> Result<McpStatus, String> {
    update(&app, |config| config.token = new_token())?;
    emit_status(&app);
    Ok(status(&app))
}

#[tauri::command]
pub fn mcp_ui_reply(state: State<'_, McpState>, id: u64, result: Value) {
    if let Some(reply) = state.ui.lock().unwrap().remove(&id) {
        let _ = reply.send(result);
    }
}

/// Asks the frontend to do something and returns the `data` of its answer.
async fn ui_request(app: &AppHandle, action: &str, params: Value) -> Result<Value, ToolError> {
    let state = app.state::<McpState>();
    let id = state.next_ui_id.fetch_add(1, Ordering::Relaxed);
    let (reply, answer) = oneshot::channel();
    state.ui.lock().unwrap().insert(id, reply);
    let wait = Duration::from_secs(if action == "start_session" { 60 } else { 15 });
    let answer = match app.emit("mcp-ui-request", json!({ "id": id, "action": action, "params": params })) {
        Ok(()) => tokio::time::timeout(wait, answer).await.ok().and_then(Result::ok),
        Err(_) => None,
    };
    state.ui.lock().unwrap().remove(&id);
    let mut answer = answer.ok_or_else(|| ToolError::new("gui_unavailable", NO_ANSWER))?;
    if answer["ok"] == true {
        Ok(answer["data"].take())
    } else {
        let message = answer["error"].as_str().unwrap_or("The ScrcpyGUI window reported an error");
        Err(ToolError::failed(message))
    }
}
