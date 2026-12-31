//! Bridge to the Claude Code CLI.
//!
//! Glint runs `claude -p <prompt> --output-format stream-json --verbose
//! --include-partial-messages` and turns the event stream into a handful of
//! UI-friendly [`Event`]s. Follow-up questions pass `--resume <session_id>`,
//! so a conversation in the panel is a real Claude Code session that can be
//! continued in a terminal with `claude --resume <id>`.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::Value;

use crate::config::ClaudeConfig;
use crate::paths;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The answer to this question has begun, in this session. From here on
    /// the question is saved, and the session can be resumed.
    Session(String),
    /// A chunk of assistant text, to append.
    Text(String),
    /// Claude started a new assistant message after earlier output (e.g.
    /// after a tool call); the UI should start a new paragraph.
    MessageBreak,
    /// Claude is using a tool. `detail` is a one-line summary (command, path, query...).
    ToolUse { name: String, detail: String },
    /// The run finished.
    Done { session_id: Option<String>, cost_usd: Option<f64>, duration_ms: Option<u64>, is_error: bool },
    /// What went wrong: the process died, or its result is an error; human-readable.
    Error(String),
}

pub struct Request {
    pub prompt: String,
    /// Resume this session (follow-up question).
    pub session_id: Option<String>,
    pub cwd: PathBuf,
    /// More command-line arguments for `claude`.
    pub extra_args: Vec<String>,
}

/// A running `claude` process. Dropping it does not kill it; call [`Handle::cancel`].
#[derive(Clone)]
pub struct Handle {
    child: Arc<Mutex<Option<Child>>>,
}

impl Handle {
    pub fn cancel(&self) {
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// GUI apps launched from Finder/launchd get a minimal `PATH`. Ask the
/// user's login shell for the real one once, so `claude` and the tools it
/// runs (git, node, python...) behave like they do in a terminal.
pub fn login_path() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        let from_shell = Command::new(&shell)
            .args(["-l", "-c", "printf '%s' \"$PATH\""])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .filter(|p| !p.trim().is_empty());
        let mut path = from_shell.unwrap_or_else(|| std::env::var("PATH").unwrap_or_default());
        let home = paths::home();
        for extra in [
            home.join(".local/bin"),
            home.join(".claude/local"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ] {
            let extra = extra.to_string_lossy();
            if !path.split(':').any(|p| p == extra) {
                path.push(':');
                path.push_str(&extra);
            }
        }
        path
    })
}

/// Locate the `claude` binary.
pub fn find_binary(cfg: &ClaudeConfig) -> Option<PathBuf> {
    if !cfg.binary.is_empty() {
        let p = paths::expand(&cfg.binary);
        return p.exists().then_some(p);
    }
    login_path().split(':').map(|dir| Path::new(dir).join("claude")).find(|p| p.is_file())
}

/// A chat to carry on in a terminal.
pub struct Continue<'a> {
    pub session_id: Option<&'a str>,
    /// Where the chat has been running.
    pub cwd: &'a Path,
    /// Sent right away; empty = just open the chat.
    pub say: &'a str,
}

/// The shell command that continues a chat, and the folder to run it in.
pub fn continue_in_terminal(cfg: &ClaudeConfig, chat: Continue) -> (String, PathBuf) {
    let binary = find_binary(cfg).map_or("claude".to_string(), |b| b.to_string_lossy().into_owned());
    let own = paths::data_dir().join("chats");
    let _ = std::fs::create_dir_all(&own);
    continue_command(&binary, chat, paths::home(), &own)
}

/// Claude Code asks whether to trust a folder the first time it runs there,
/// but for the home folder every time (its default answer: exit). Chats that
/// live there go on in Glint's `own` empty folder, trusted once. (Not with
/// `--add-dir ~`: that asks every time too. Claude can still open your files.)
fn continue_command(binary: &str, chat: Continue, home: &Path, own: &Path) -> (String, PathBuf) {
    let mut cmd = sh_quote(binary);
    if let Some(id) = chat.session_id {
        cmd.push_str(&format!(" --resume {}", sh_quote(id)));
    }
    let dir = if chat.cwd == home { own } else { chat.cwd };
    if !chat.say.trim().is_empty() {
        cmd.push_str(&format!(" -- {}", sh_quote(chat.say.trim())));
    }
    (cmd, dir.to_path_buf())
}

pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Start a question. `on_event` is called from a background thread.
pub fn ask(
    cfg: &ClaudeConfig,
    req: Request,
    on_event: impl Fn(Event) + Send + 'static,
) -> Result<Handle, String> {
    let binary = find_binary(cfg).ok_or_else(|| {
        "Couldn't find the `claude` CLI. Install Claude Code (https://claude.com/claude-code) \
         or set [claude] binary in ~/.config/glint/config.toml."
            .to_string()
    })?;

    let mut cmd = Command::new(binary);
    cmd.arg("-p")
        .args(["--output-format", "stream-json", "--verbose", "--include-partial-messages"]);
    if let Some(id) = &req.session_id {
        cmd.args(["--resume", id]);
    }
    if !cfg.model.is_empty() {
        cmd.args(["--model", &cfg.model]);
    }
    if !cfg.permission_mode.is_empty() {
        cmd.args(["--permission-mode", &cfg.permission_mode]);
    }
    if !cfg.allowed_tools.is_empty() {
        cmd.arg("--allowed-tools").args(&cfg.allowed_tools);
    }
    if !cfg.append_system_prompt.is_empty() {
        cmd.args(["--append-system-prompt", &cfg.append_system_prompt]);
    }
    cmd.args(&req.extra_args);
    // Last, after `--`: a question may start with a dash.
    cmd.args(["--", &req.prompt]);
    cmd.current_dir(&req.cwd)
        .env("PATH", login_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| format!("Failed to start claude: {e}"))?;
    let stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let handle = Handle { child: Arc::new(Mutex::new(Some(child))) };
    let reaper = handle.clone();
    // Read all along: with its pipe full, `claude` would wait for ever.
    let errors = std::thread::spawn(move || {
        let mut err = Vec::new();
        let _ = stderr.read_to_end(&mut err);
        String::from_utf8_lossy(&err).trim().to_string()
    });

    std::thread::Builder::new()
        .name("glint-claude".into())
        .spawn(move || {
            let mut parser = StreamParser::default();
            let mut finished = false;
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                for ev in parser.feed(&line) {
                    finished |= matches!(ev, Event::Done { .. });
                    on_event(ev);
                }
            }
            let child = reaper.child.lock().unwrap().take(); // not locked while waiting
            let status = child.map(|mut c| c.wait());
            if !finished {
                match status {
                    // `None` means the run was cancelled by the user.
                    None => on_event(Event::Done { session_id: parser.session_id, cost_usd: None, duration_ms: None, is_error: false }),
                    Some(_) => on_event(Event::Error(
                        errors.join().ok().filter(|e| !e.is_empty()).unwrap_or_else(|| "claude exited without a result.".into()),
                    )),
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(handle)
}

/// Turns stream-json lines into [`Event`]s. Separate from the process
/// plumbing so it can be tested against recorded output.
#[derive(Default)]
pub struct StreamParser {
    pub session_id: Option<String>,
    emitted_text: bool,
    began: bool,
}

impl StreamParser {
    pub fn feed(&mut self, line: &str) -> Vec<Event> {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return vec![] };
        if self.session_id.is_none() {
            if let Some(id) = v.get("session_id").and_then(Value::as_str) {
                self.session_id = Some(id.to_string());
            }
        }
        let mut out = Vec::new();
        match v.get("type").and_then(Value::as_str) {
            Some("stream_event") => {
                if !self.began
                    && let Some(id) = &self.session_id
                {
                    self.began = true;
                    out.push(Event::Session(id.clone()));
                }
                let ev = &v["event"];
                match ev["type"].as_str() {
                    Some("message_start") if self.emitted_text => out.push(Event::MessageBreak),
                    Some("content_block_delta") if ev["delta"]["type"] == "text_delta" => {
                        if let Some(t) = ev["delta"]["text"].as_str() {
                            self.emitted_text = true;
                            out.push(Event::Text(t.to_string()));
                        }
                    }
                    _ => {}
                }
            }
            // Complete assistant messages repeat the streamed text; we only
            // need them for tool calls, whose full input is known here.
            Some("assistant") => {
                if let Some(blocks) = v["message"]["content"].as_array() {
                    for b in blocks.iter().filter(|b| b["type"] == "tool_use") {
                        let name = b["name"].as_str().unwrap_or("tool").to_string();
                        out.push(Event::ToolUse { detail: tool_detail(&b["input"]), name });
                    }
                }
            }
            Some("result") => {
                let is_error = v["is_error"].as_bool().unwrap_or(false);
                // "Not logged in · Please run /login" is said only here.
                let why = v["result"].as_str().or_else(|| v["errors"][0].as_str()).unwrap_or("").trim();
                if is_error && !why.is_empty() {
                    out.push(Event::Error(why.to_string()));
                }
                out.push(Event::Done {
                    session_id: v["session_id"].as_str().map(String::from).or_else(|| self.session_id.clone()),
                    cost_usd: v["total_cost_usd"].as_f64(),
                    duration_ms: v["duration_ms"].as_u64(),
                    is_error,
                });
            }
            _ => {}
        }
        out
    }
}

/// The most informative single field of a tool call's input.
fn tool_detail(input: &Value) -> String {
    const KEYS: &[&str] = &["command", "file_path", "path", "pattern", "query", "url", "description", "prompt"];
    let raw = KEYS.iter().find_map(|k| input.get(*k).and_then(Value::as_str)).unwrap_or("");
    let line = raw.lines().next().unwrap_or("");
    let line = line.replace(&*paths::home().to_string_lossy(), "~");
    if line.chars().count() > 80 { format!("{}…", line.chars().take(79).collect::<String>()) } else { line }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continues_in_a_terminal() {
        let (home, own) = (Path::new("/Users/me"), Path::new("/Users/me/Library/Application Support/Glint/chats"));
        let cmd = |session_id, cwd: &str, say| continue_command("/Users/me/.local/bin/claude", Continue { session_id, cwd: Path::new(cwd), say }, home, own);
        // A project folder: right there.
        assert_eq!(cmd(Some("ab-1"), "/Users/me/my code", ""), ("'/Users/me/.local/bin/claude' --resume 'ab-1'".into(), "/Users/me/my code".into()));
        // The home folder: in Glint's own.
        assert_eq!(
            cmd(Some("ab-1"), "/Users/me", "Continue."),
            ("'/Users/me/.local/bin/claude' --resume 'ab-1' -- 'Continue.'".into(), own.to_path_buf())
        );
        // What you typed goes along, whatever is in it.
        assert_eq!(cmd(None, "/x", " what's $HOME; `ls`? ").0, r#"'/Users/me/.local/bin/claude' -- 'what'\''s $HOME; `ls`?'"#);
    }

    /// `ask` with a shell script in place of `claude`; the events until it ends.
    fn ask_fake(name: &str, script: &str, prompt: &str) -> Vec<Event> {
        use std::os::unix::fs::PermissionsExt;
        let file = std::env::temp_dir().join(format!("glint-claude-{name}-{}", std::process::id()));
        std::fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cfg = ClaudeConfig { binary: file.to_string_lossy().into_owned(), allowed_tools: vec!["Read".into()], ..Default::default() };
        let req = Request { prompt: prompt.into(), session_id: None, cwd: std::env::temp_dir(), extra_args: vec![] };
        let (tx, rx) = std::sync::mpsc::channel();
        let run = ask(&cfg, req, move |ev| drop(tx.send(ev))).unwrap();
        let mut events = Vec::new();
        while let Ok(ev) = rx.recv_timeout(std::time::Duration::from_secs(5)) {
            events.push(ev);
        }
        run.cancel();
        std::fs::remove_file(file).unwrap();
        events
    }

    #[test]
    fn much_on_stderr_does_not_block() {
        let script = r#"head -c 300000 /dev/zero | tr '\0' x >&2; echo '{"type":"result","is_error":false,"session_id":"a"}'"#;
        assert!(matches!(ask_fake("stderr", script, "hi")[..], [Event::Done { is_error: false, .. }]));
        assert_eq!(ask_fake("dies", "echo no network >&2; exit 1", "hi"), [Event::Error("no network".into())]);
    }

    #[test]
    fn a_question_may_start_with_a_dash() {
        // As a parser of options sees it: after `--`, and nothing follows.
        let script = r#"while [ "$1" != -- ]; do [ $# = 0 ] && exit; shift; done; [ $# = 2 ] && echo "$2" >&2"#;
        assert_eq!(ask_fake("dash", script, "--what does this flag do"), [Event::Error("--what does this flag do".into())]);
    }

    #[test]
    fn says_what_went_wrong() {
        let mut p = StreamParser::default();
        let done = Event::Done { session_id: Some("abc".into()), cost_usd: None, duration_ms: None, is_error: true };
        let line = r#"{"type":"result","subtype":"success","is_error":true,"session_id":"abc","result":"Not logged in · Please run /login"}"#;
        assert_eq!(p.feed(line), [Event::Error("Not logged in · Please run /login".into()), done.clone()]);
        let line = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"session_id":"abc","errors":["No conversation found"]}"#;
        assert_eq!(p.feed(line), [Event::Error("No conversation found".into()), done]);
    }

    #[test]
    fn parses_stream() {
        let lines = [
            r#"{"type":"system","subtype":"init","session_id":"abc"}"#,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{}},"session_id":"abc"}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hel"}},"session_id":"abc"}"#,
            r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"lo"}},"session_id":"abc"}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hello"},{"type":"tool_use","name":"Bash","input":{"command":"git status\nmore"}}]},"session_id":"abc"}"#,
            r#"{"type":"stream_event","event":{"type":"message_start","message":{}},"session_id":"abc"}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":900,"total_cost_usd":0.01,"session_id":"abc","result":"Hello"}"#,
        ];
        let mut p = StreamParser::default();
        let events: Vec<Event> = lines.iter().flat_map(|l| p.feed(l)).collect();
        assert_eq!(
            events,
            vec![
                Event::Session("abc".into()),
                Event::Text("Hel".into()),
                Event::Text("lo".into()),
                Event::ToolUse { name: "Bash".into(), detail: "git status".into() },
                Event::MessageBreak,
                Event::Done { session_id: Some("abc".into()), cost_usd: Some(0.01), duration_ms: Some(900), is_error: false },
            ]
        );
    }
}
