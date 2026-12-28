//! Local host task executor for 「共用电脑」 spaces.
//! Runs directly in the bound working directory using the host user's environment and CLIs.
use crate::{Error, Machine, Task, TaskOutcome, check_workdir};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread::{self, sleep},
    time::{Duration, Instant},
};

const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_ANSWER_CHARS: usize = 12_000;
const MAX_TASK_WALL_SECS: u64 = 1800;
const RENEW_INTERVAL_SECS: u64 = 10;

fn valid_thread(engine: &str, thread: &str) -> bool {
    if engine == "opencode" {
        thread.strip_prefix("ses_").is_some_and(|s| {
            (8..=100).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
    } else {
        thread.len() == 36
            && thread
                .bytes()
                .all(|b| b == b'-' || (b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn read_bounded<R: Read>(mut reader: R, limit: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len() < limit {
                    let keep = n.min(limit - buf.len());
                    buf.extend_from_slice(&chunk[..keep]);
                }
            }
            Err(_) => break,
        }
    }
    buf
}

struct LaunchSpec {
    program: &'static str,
    args: Vec<String>,
    stdin_payload: String,
    answer_file: Option<PathBuf>,
}

fn build_launch(task: &Task) -> Result<LaunchSpec, String> {
    let thread = match task.thread.as_deref() {
        Some(t) if valid_thread(&task.engine, t) => Some(t),
        Some(_) => return Err("无效的会话续接标识".into()),
        None => None,
    };

    match task.engine.as_str() {
        "claude" => {
            let mut args = vec![
                "-p".into(),
                "--output-format".into(),
                "json".into(),
                "--permission-mode".into(),
                "acceptEdits".into(),
            ];
            if let Some(t) = thread {
                args.push("--resume".into());
                args.push(t.into());
            }
            Ok(LaunchSpec {
                program: "claude",
                args,
                stdin_payload: task.text.clone(),
                answer_file: None,
            })
        }
        "opencode" => {
            let mut args = vec!["run".into(), "--format".into(), "json".into()];
            if let Some(t) = thread {
                args.push("--session".into());
                args.push(t.into());
            }
            Ok(LaunchSpec {
                program: "opencode",
                args,
                stdin_payload: task.text.clone(),
                answer_file: None,
            })
        }
        "codex" => {
            let answer_file = env::temp_dir().join(format!(
                "calvino-node-answer-{}-{}.txt",
                std::process::id(),
                task.run
            ));
            let mut args = vec![
                "exec".into(),
                "--skip-git-repo-check".into(),
                "--json".into(),
                "-o".into(),
                answer_file.to_string_lossy().into_owned(),
            ];
            if let Some(t) = thread {
                args.push("resume".into());
                args.push(t.into());
            }
            args.push("-".into());
            Ok(LaunchSpec {
                program: "codex",
                args,
                stdin_payload: task.text.clone(),
                answer_file: Some(answer_file),
            })
        }
        "agy" => {
            let mut args = vec![
                "--no-server".into(),
                "--disable-slash-commands".into(),
                "--mode".into(),
                "accept-edits".into(),
                "--input-format".into(),
                "stream-json".into(),
                "--output-format".into(),
                "stream-json".into(),
                "-p".into(),
                String::new(),
            ];
            if let Some(t) = thread {
                args.push("--conversation".into());
                args.push(t.into());
            }
            let payload = format!(
                "{}\n",
                json!({ "event": "user", "message": { "content": task.text } })
            );
            Ok(LaunchSpec {
                program: "agy",
                args,
                stdin_payload: payload,
                answer_file: None,
            })
        }
        "grok" => {
            let mut args = vec![
                "--permission-mode".into(),
                "acceptEdits".into(),
                "--output-format".into(),
                "json".into(),
            ];
            if let Some(t) = thread {
                args.push("--resume".into());
                args.push(t.into());
            }
            args.push("-p".into());
            args.push("-".into());
            Ok(LaunchSpec {
                program: "grok",
                args,
                stdin_payload: task.text.clone(),
                answer_file: None,
            })
        }
        "cursor" => {
            let mut args = vec![
                "-p".into(),
                "--trust".into(),
                "--output-format".into(),
                "json".into(),
            ];
            if let Some(t) = thread {
                args.push("--resume".into());
                args.push(t.into());
            }
            Ok(LaunchSpec {
                program: "cursor-agent",
                args,
                stdin_payload: task.text.clone(),
                answer_file: None,
            })
        }
        _ => Err("missing".into()),
    }
}

fn classify_failure(combined: &str) -> String {
    let lower = combined.to_ascii_lowercase();
    if lower.contains("rate limit")
        || lower.contains("quota exceeded")
        || lower.contains("too many requests")
        || lower.contains("free usage limit")
    {
        return "limited".into();
    }
    if lower.contains("not logged in")
        || lower.contains("please login")
        || lower.contains("authentication required")
        || lower.contains("unauthorized")
    {
        return "login".into();
    }
    let snippet = combined.trim();
    if snippet.is_empty() {
        "failed".into()
    } else {
        truncate_chars(snippet, 300)
    }
}

pub fn parse_output(
    engine: &str,
    stdout: &str,
    codex_answer: Option<&str>,
    fallback_thread: Option<&str>,
) -> Result<(String, Option<String>), String> {
    let lines: Vec<&str> = stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();

    match engine {
        "claude" => {
            let mut answer = None;
            let mut thread = fallback_thread.map(str::to_owned);
            for line in &lines {
                if let Ok(v) = serde_json::from_str::<Value>(line)
                    && v.get("type").and_then(Value::as_str) == Some("result")
                {
                    if v.get("is_error").and_then(Value::as_bool) == Some(true) {
                        return Err(classify_failure(
                            v.get("result").and_then(Value::as_str).unwrap_or(stdout),
                        ));
                    }
                    if let Some(s) = v.get("session_id").and_then(Value::as_str) {
                        thread = Some(s.to_owned());
                    }
                    if let Some(r) = v.get("result").and_then(Value::as_str) {
                        answer = Some(r.to_owned());
                    }
                }
            }
            let text = answer
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "failed".to_owned())?;
            Ok((truncate_chars(&text, MAX_ANSWER_CHARS), thread))
        }
        "opencode" => {
            let mut parts = Vec::new();
            let mut thread = fallback_thread.map(str::to_owned);
            for line in &lines {
                if let Ok(v) = serde_json::from_str::<Value>(line) {
                    if v.get("type").and_then(Value::as_str) == Some("error") {
                        return Err(classify_failure(line));
                    }
                    if v.get("type").and_then(Value::as_str) == Some("text") {
                        if let Some(s) = v.get("sessionID").and_then(Value::as_str) {
                            thread = Some(s.to_owned());
                        }
                        if let Some(t) = v.pointer("/part/text").and_then(Value::as_str) {
                            parts.push(t.to_owned());
                        }
                    }
                }
            }
            let text = parts.join("\n").trim().to_owned();
            if text.is_empty() {
                return Err("failed".into());
            }
            Ok((truncate_chars(&text, MAX_ANSWER_CHARS), thread))
        }
        "codex" => {
            let mut thread = fallback_thread.map(str::to_owned);
            for line in &lines {
                if let Ok(v) = serde_json::from_str::<Value>(line)
                    && v.get("type").and_then(Value::as_str) == Some("thread.started")
                    && let Some(t) = v.get("thread_id").and_then(Value::as_str)
                {
                    thread = Some(t.to_owned());
                }
            }
            let text = codex_answer
                .unwrap_or("")
                .trim()
                .to_owned();
            if text.is_empty() {
                return Err("failed".into());
            }
            Ok((truncate_chars(&text, MAX_ANSWER_CHARS), thread))
        }
        "agy" => {
            let mut result_val: Option<Value> = None;
            for line in &lines {
                if let Ok(v) = serde_json::from_str::<Value>(line)
                    && v.get("event").and_then(Value::as_str) == Some("result")
                    && let Some(r) = v.get("result")
                {
                    result_val = Some(r.clone());
                }
            }
            let r = result_val.ok_or_else(|| "failed".to_owned())?;
            if r.get("error").is_some_and(|e| !e.is_null()) {
                return Err(classify_failure(&r.to_string()));
            }
            let thread = r
                .get("conversation_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| fallback_thread.map(str::to_owned));
            let text = r
                .get("response")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            if text.is_empty() {
                return Err("failed".into());
            }
            Ok((truncate_chars(&text, MAX_ANSWER_CHARS), thread))
        }
        "grok" => {
            let v: Value = serde_json::from_str(stdout.trim()).map_err(|_| "failed".to_owned())?;
            if v.get("error").is_some_and(|e| !e.is_null())
                || v.get("is_error").and_then(Value::as_bool) == Some(true)
            {
                return Err(classify_failure(stdout));
            }
            let thread = v
                .get("sessionId")
                .or_else(|| v.get("session_id"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| fallback_thread.map(str::to_owned));
            let text = v
                .get("text")
                .or_else(|| v.get("result"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            if text.is_empty() {
                return Err("failed".into());
            }
            Ok((truncate_chars(&text, MAX_ANSWER_CHARS), thread))
        }
        "cursor" => {
            let v: Value = serde_json::from_str(stdout.trim()).map_err(|_| "failed".to_owned())?;
            if v.get("is_error").and_then(Value::as_bool) == Some(true)
                || v.get("type").and_then(Value::as_str) != Some("result")
            {
                return Err(classify_failure(stdout));
            }
            let thread = v
                .get("session_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| fallback_thread.map(str::to_owned));
            let text = v
                .get("result")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            if text.is_empty() {
                return Err("failed".into());
            }
            Ok((truncate_chars(&text, MAX_ANSWER_CHARS), thread))
        }
        _ => Err("missing".into()),
    }
}

pub fn execute(machine: &Machine, identity_path: &Path, task: &Task) -> Result<TaskOutcome, Error> {
    let Some(workdir_raw) = machine.workdir() else {
        return Ok(TaskOutcome::Failed {
            error: "workdir".into(),
        });
    };
    let Ok(workdir) = check_workdir(Path::new(workdir_raw)) else {
        return Ok(TaskOutcome::Failed {
            error: "workdir".into(),
        });
    };
    let spec = match build_launch(task) {
        Ok(s) => s,
        Err(error) => return Ok(TaskOutcome::Failed { error }),
    };

    let mut cmd = Command::new(spec.program);
    cmd.args(&spec.args)
        .current_dir(&workdir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if let Some(file) = spec.answer_file {
                let _ = fs::remove_file(file);
            }
            return Ok(TaskOutcome::Failed {
                error: "missing".into(),
            });
        }
        Err(_) => {
            if let Some(file) = spec.answer_file {
                let _ = fs::remove_file(file);
            }
            return Ok(TaskOutcome::Failed {
                error: "failed".into(),
            });
        }
    };

    if let Some(mut stdin) = child.stdin.take() {
        let payload = spec.stdin_payload;
        thread::spawn(move || {
            let _ = stdin.write_all(payload.as_bytes());
        });
    }
    let stdout_handle = child
        .stdout
        .take()
        .map(|s| thread::spawn(move || read_bounded(s, MAX_OUTPUT_BYTES)));
    let stderr_handle = child
        .stderr
        .take()
        .map(|s| thread::spawn(move || read_bounded(s, MAX_OUTPUT_BYTES / 4)));

    let start = Instant::now();
    let mut last_renew = Instant::now();
    let mut last_lease_ok = Instant::now();
    let lease_limit = Duration::from_millis(task.lease_ms.unwrap_or(90_000).max(30_000));

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(file) = spec.answer_file {
                    let _ = fs::remove_file(file);
                }
                return Ok(TaskOutcome::Failed {
                    error: "failed".into(),
                });
            }
        }
        if start.elapsed() > Duration::from_secs(MAX_TASK_WALL_SECS) {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(file) = spec.answer_file {
                let _ = fs::remove_file(file);
            }
            return Ok(TaskOutcome::Failed {
                error: "timeout".into(),
            });
        }
        if last_renew.elapsed() >= Duration::from_secs(RENEW_INTERVAL_SECS) {
            last_renew = Instant::now();
            match machine.renew_task(identity_path, &task.run) {
                Ok(true) => {
                    last_lease_ok = Instant::now();
                }
                Ok(false) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(file) = spec.answer_file {
                        let _ = fs::remove_file(file);
                    }
                    return Ok(TaskOutcome::Cancelled);
                }
                Err(Error::Revoked) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(file) = spec.answer_file {
                        let _ = fs::remove_file(file);
                    }
                    return Err(Error::Revoked);
                }
                Err(Error::Unavailable) => {
                    if last_lease_ok.elapsed() >= lease_limit {
                        let _ = child.kill();
                        let _ = child.wait();
                        if let Some(file) = spec.answer_file {
                            let _ = fs::remove_file(file);
                        }
                        return Ok(TaskOutcome::Failed {
                            error: "timeout".into(),
                        });
                    }
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(file) = spec.answer_file {
                        let _ = fs::remove_file(file);
                    }
                    return Ok(TaskOutcome::Cancelled);
                }
            }
        }
        sleep(Duration::from_millis(250));
    };

    let stdout_bytes = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr_bytes = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let stderr = String::from_utf8_lossy(&stderr_bytes);

    let codex_answer = spec
        .answer_file
        .as_ref()
        .and_then(|file| fs::read_to_string(file).ok());
    if let Some(file) = spec.answer_file {
        let _ = fs::remove_file(file);
    }

    if !status.success() {
        let combined = format!("{stdout}\n{stderr}");
        return Ok(TaskOutcome::Failed {
            error: classify_failure(&combined),
        });
    }

    match parse_output(
        &task.engine,
        &stdout,
        codex_answer.as_deref(),
        task.thread.as_deref(),
    ) {
        Ok((answer, thread)) => Ok(TaskOutcome::Done { answer, thread }),
        Err(error) => Ok(TaskOutcome::Failed { error }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_supported_engines() {
        let (a, t) = parse_output(
            "claude",
            r#"{"type":"result","is_error":false,"session_id":"11111111-1111-1111-1111-111111111111","result":"hello"}"#,
            None,
            None,
        )
        .unwrap();
        assert_eq!(a, "hello");
        assert_eq!(t.as_deref(), Some("11111111-1111-1111-1111-111111111111"));

        let (a, t) = parse_output(
            "opencode",
            "{\"type\":\"text\",\"sessionID\":\"ses_abcdefgh12\",\"part\":{\"text\":\"ok\"}}",
            None,
            None,
        )
        .unwrap();
        assert_eq!(a, "ok");
        assert_eq!(t.as_deref(), Some("ses_abcdefgh12"));

        let (a, t) = parse_output(
            "codex",
            r#"{"type":"thread.started","thread_id":"22222222-2222-2222-2222-222222222222"}"#,
            Some("codex reply"),
            None,
        )
        .unwrap();
        assert_eq!(a, "codex reply");
        assert_eq!(t.as_deref(), Some("22222222-2222-2222-2222-222222222222"));

        let (a, t) = parse_output(
            "agy",
            r#"{"event":"result","result":{"conversation_id":"33333333-3333-3333-3333-333333333333","response":"agy ok"}}"#,
            None,
            None,
        )
        .unwrap();
        assert_eq!(a, "agy ok");
        assert_eq!(t.as_deref(), Some("33333333-3333-3333-3333-333333333333"));

        let (a, t) = parse_output(
            "grok",
            r#"{"sessionId":"44444444-4444-4444-4444-444444444444","text":"grok ok"}"#,
            None,
            None,
        )
        .unwrap();
        assert_eq!(a, "grok ok");
        assert_eq!(t.as_deref(), Some("44444444-4444-4444-4444-444444444444"));

        let (a, t) = parse_output(
            "cursor",
            r#"{"type":"result","is_error":false,"session_id":"55555555-5555-5555-5555-555555555555","result":"cursor ok"}"#,
            None,
            None,
        )
        .unwrap();
        assert_eq!(a, "cursor ok");
        assert_eq!(t.as_deref(), Some("55555555-5555-5555-5555-555555555555"));
    }

    #[test]
    fn rejects_invalid_thread_ids() {
        assert!(!valid_thread("claude", "--malicious"));
        assert!(!valid_thread("opencode", "bad"));
        assert!(valid_thread("opencode", "ses_valid_123456"));
    }
}
