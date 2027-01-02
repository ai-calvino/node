//! Blocking machine enrollment API. Desktop callers should schedule calls off the UI thread.
#[cfg(windows)]
mod dpapi;
pub mod login;
pub mod runner;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::{
    env,
    fs::{self, DirBuilder, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Serialize, Deserialize)]
struct Identity {
    server: String,
    id: String,
    token: String,
    #[serde(default)]
    workdir: Option<String>,
}

pub struct Machine {
    identity: Identity,
    http: ureq::Agent,
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(12))
        .build()
}

#[derive(Debug, Clone, Deserialize)]
pub struct Task {
    pub run: String,
    pub cid: String,
    pub engine: String,
    pub text: String,
    pub thread: Option<String>,
    #[serde(rename = "leaseMs")]
    pub lease_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub enum TaskOutcome {
    Done {
        answer: String,
        thread: Option<String>,
    },
    Failed {
        error: String,
    },
    Cancelled,
}

#[derive(Deserialize)]
pub struct Reply {
    pub state: String,
    pub name: Option<String>,
    pub workdir: Option<String>,
    pub space: Option<String>,
    #[serde(rename = "lastSeen")]
    pub last_seen: Option<u64>,
    pub task: Option<Task>,
    pub active: Option<bool>,
    pub accepted: Option<bool>,
    fingerprint: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Error {
    Storage,
    Revoked,
    Unavailable,
    Denied,
}
impl Error {
    pub fn description(&self) -> String {
        match self {
            Self::Storage => "无法访问或清理本地凭据，请检查文件权限",
            Self::Revoked => "授权已撤销、无效或配对已过期",
            Self::Unavailable => "暂时无法联系 Calvino，请检查网络和服务地址",
            Self::Denied => "服务器拒绝了本次操作，请检查配对码和机器状态",
        }
        .into()
    }
}

pub fn check_workdir(path: &Path) -> Result<String, String> {
    let resolved = fs::canonicalize(path).map_err(|_| "工作目录不存在或无法访问")?;
    let info = fs::metadata(&resolved).map_err(|_| "无法读取工作目录信息")?;
    if !info.is_dir() {
        return Err("工作目录必须是已存在的文件夹".into());
    }
    let text = resolved
        .to_str()
        .ok_or("工作目录路径必须为有效的 UTF-8 字符")?
        .trim();
    if text.is_empty() || text.len() > 512 || text.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("工作目录路径无效或过长（最多 512 字节）".into());
    }
    Ok(text.to_owned())
}

pub fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 63
        || !name.as_bytes()[0].is_ascii_alphanumeric()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return Err(
            "机器名称须以字母或数字开头，仅可包含字母、数字、点、下划线和连字符，最多 63 位".into(),
        );
    }
    Ok(())
}
fn valid_room(id: &str) -> bool {
    id.strip_prefix("private_").is_some_and(|s| {
        (36..=64).contains(&s.len())
            && s.bytes()
                .all(|c| c == b'-' || c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}
fn secret(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
pub fn check_server(server: &str) -> Result<(), String> {
    if server == "https://ai.calvino.top" {
        return Ok(());
    }
    if let Some(host) = server
        .strip_prefix("https://")
        .and_then(|s| s.strip_suffix(".preview.calvino.top"))
        && host.len() == 24
        && host
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Ok(());
    }
    #[cfg(debug_assertions)]
    if server
        .strip_prefix("http://127.0.0.1:")
        .is_some_and(|s| s.parse::<u16>().is_ok())
    {
        return Ok(());
    }
    Err("仅允许 Calvino HTTPS 站点，请从空间设置复制命令".into())
}

pub fn identity_path() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let dir =
        PathBuf::from(env::var_os("LOCALAPPDATA").ok_or("缺少 LOCALAPPDATA")?).join("Calvino/Node");
    #[cfg(unix)]
    let home = PathBuf::from(env::var_os("HOME").ok_or("缺少 HOME")?);
    #[cfg(target_os = "macos")]
    let dir = home.join("Library/Application Support/Calvino/Node");
    #[cfg(all(unix, not(target_os = "macos")))]
    let dir = home.join(".local/state/calvino-node");
    if !dir.is_absolute() {
        return Err("配置目录必须使用绝对路径".into());
    }
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder
        .recursive(true)
        .create(&dir)
        .map_err(|_| "无法创建机器配置目录")?;
    let info = dir.symlink_metadata().map_err(|_| "无法访问机器配置目录")?;
    if !info.is_dir() {
        return Err("机器配置目录无效".into());
    }
    #[cfg(unix)]
    if info.permissions().mode() & 0o077 != 0 {
        return Err("机器配置目录必须是当前用户的私有目录，权限 0700".into());
    }
    Ok(dir.join(if cfg!(windows) {
        "identity.dpapi"
    } else {
        "identity.json"
    }))
}

fn new_token() -> Result<String, String> {
    let mut entropy = [0u8; 32];
    getrandom::getrandom(&mut entropy).map_err(|_| "设备随机源不可用")?;
    Ok(entropy.iter().map(|b| format!("{b:02x}")).collect())
}

fn fingerprint(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))[..16].to_string()
}

impl Machine {
    pub fn fingerprint(&self) -> String {
        fingerprint(&self.identity.token)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let metadata = path
            .symlink_metadata()
            .map_err(|_| "没有本机配对信息，请先运行 calvino node join")?;
        if !metadata.is_file() || metadata.len() > 8192 {
            return Err("机器凭据文件无效".into());
        }
        #[cfg(unix)]
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err("机器凭据必须是私有的普通文件，权限 0600".into());
        }
        let data = fs::read(path).map_err(|_| "读取机器凭据失败")?;
        #[cfg(windows)]
        let data = dpapi::unprotect(&data)?;
        let identity: Identity = serde_json::from_slice(&data).map_err(|_| "机器凭据格式无效")?;
        let device = Self {
            identity,
            http: agent(),
        };
        check_server(&device.identity.server)?;
        if !valid_room(&device.identity.id) || !secret(&device.identity.token) {
            return Err("机器凭据无效".into());
        }
        Ok(device)
    }
    fn save(&self, path: &Path) -> Result<(), String> {
        let data = serde_json::to_vec(&self.identity).map_err(|_| "无法保存机器凭据")?;
        #[cfg(windows)]
        let data = dpapi::protect(&data)?;
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|_| "无法写入凭据，请检查权限和已有绑定")?;
        if file.write_all(&data).and_then(|_| file.sync_all()).is_err() {
            let _ = fs::remove_file(path);
            return Err("保存机器凭据失败".into());
        }
        Ok(())
    }
    fn clear(&self, path: &Path) -> Result<(), String> {
        if !path.exists() {
            return Ok(());
        }
        if Self::load(path)?.identity.token == self.identity.token {
            fs::remove_file(path).map_err(|_| "清除本地凭据失败")?;
        }
        Ok(())
    }
    fn send(&self, body: serde_json::Value) -> Result<Reply, Error> {
        let response = self
            .http
            .post(&format!("{}/api/family/node", self.identity.server))
            .set("Authorization", &format!("Bearer {}", self.identity.token))
            .send_json(body);
        match response {
            Ok(resp) if resp.status() == 200 => {
                serde_json::from_reader(resp.into_reader().take(65536)).map_err(|_| Error::Denied)
            }
            Err(ureq::Error::Status(403, resp)) if resp.content_type() == "application/json" => {
                let reply: serde_json::Value =
                    serde_json::from_reader(resp.into_reader().take(4096))
                        .map_err(|_| Error::Denied)?;
                if reply["status"] == 403 {
                    Err(Error::Revoked)
                } else {
                    Err(Error::Denied)
                }
            }
            Err(ureq::Error::Transport(_)) | Err(ureq::Error::Status(429 | 500..=599, _)) => {
                Err(Error::Unavailable)
            }
            _ => Err(Error::Denied),
        }
    }
    fn request(&self, op: &str) -> Result<Reply, Error> {
        self.send(json!({"id":self.identity.id,"op":op}))
    }
    fn linked_body(&self, body: serde_json::Value, path: &Path) -> Result<Reply, Error> {
        let result = self.send(body);
        if matches!(result, Err(Error::Revoked)) {
            self.clear(path).map_err(|_| Error::Storage)?;
        }
        result
    }
    pub fn claim(
        server: &str,
        name: &str,
        code: &str,
        workdir: &Path,
    ) -> Result<(Self, String), String> {
        check_server(server)?;
        check_name(name)?;
        let workdir = check_workdir(workdir)?;
        let (id, ticket) = code
            .split_once('.')
            .filter(|(id, ticket)| valid_room(id) && secret(ticket))
            .ok_or("配对码格式无效")?;
        let device = Self {
            identity: Identity {
                server: server.to_owned(),
                id: id.to_owned(),
                token: new_token()?,
                workdir: Some(workdir.clone()),
            },
            http: agent(),
        };
        let reply = device
            .send(json!({"op":"claim","id":id,"name":name,"workdir":workdir,"ticket":ticket}))
            .map_err(|e| e.description())?;
        if reply.state != "claimed"
            || reply.fingerprint.as_deref() != Some(&device.fingerprint())
            || reply.workdir.as_deref() != Some(workdir.as_str())
        {
            return Err("服务器返回的机器指纹或工作目录不匹配".into());
        }
        Ok((device, reply.space.ok_or("没有收到空间名称")?))
    }
    pub fn server(&self) -> &str {
        &self.identity.server
    }
    pub fn workdir(&self) -> Option<&str> {
        self.identity.workdir.as_deref()
    }

    /// Poll after the user has confirmed the target space locally. No credential is
    /// persisted until the administrator has also verified the fingerprint.
    pub fn activate(&self, path: &Path) -> Result<bool, String> {
        match self.request("status") {
            Ok(r) if r.state == "approved" => {}
            Ok(r) if r.state == "claimed" => return Ok(false),
            Err(Error::Unavailable) => return Ok(false),
            Err(e) => return Err(e.description()),
            _ => return Err("未知配对状态".into()),
        }
        if let Err(e) = self.save(path) {
            let _ = self.cancel();
            return Err(e);
        }
        self.heartbeat(path).map_err(|e| match e {
            Error::Unavailable => {
                "已保存本机凭据，但首次心跳未确认。请在配对码过期前运行 calvino node run 重试。"
                    .to_owned()
            }
            other => other.description(),
        })?;
        Ok(true)
    }

    pub fn cancel(&self) -> Result<(), Error> {
        if self.request("leave")?.state != "empty" {
            return Err(Error::Denied);
        }
        Ok(())
    }
    fn linked(&self, op: &str, path: &Path) -> Result<Reply, Error> {
        let result = self.request(op);
        if matches!(result, Err(Error::Revoked)) {
            self.clear(path).map_err(|_| Error::Storage)?;
        }
        result
    }
    pub fn heartbeat(&self, path: &Path) -> Result<(), Error> {
        if self.linked("heartbeat", path)?.state != "online" {
            return Err(Error::Denied);
        }
        Ok(())
    }
    pub fn poll_task(&self, path: &Path) -> Result<Option<Task>, Error> {
        let reply = self.linked("pollTask", path)?;
        if reply.state != "online" {
            return Err(Error::Denied);
        }
        Ok(reply.task)
    }
    pub fn renew_task(&self, path: &Path, run: &str) -> Result<bool, Error> {
        let reply = self.linked_body(
            json!({"id": self.identity.id, "op": "renewTask", "run": run}),
            path,
        )?;
        Ok(reply.active.unwrap_or(false))
    }
    pub fn finish_task(&self, path: &Path, run: &str, outcome: &TaskOutcome) -> Result<(), Error> {
        let body = match outcome {
            TaskOutcome::Done { answer, thread } => json!({
                "id": self.identity.id,
                "op": "finishTask",
                "run": run,
                "outcome": "done",
                "answer": answer,
                "thread": thread,
            }),
            TaskOutcome::Failed { error } => json!({
                "id": self.identity.id,
                "op": "finishTask",
                "run": run,
                "outcome": "failed",
                "error": error,
            }),
            TaskOutcome::Cancelled => json!({
                "id": self.identity.id,
                "op": "finishTask",
                "run": run,
                "outcome": "cancelled",
            }),
        };
        let _ = self.linked_body(body, path)?;
        Ok(())
    }
    pub fn status(&self, path: &Path) -> Result<Reply, Error> {
        self.linked("status", path)
    }
    pub fn leave(&self, path: &Path) -> Result<(), Error> {
        if self.linked("leave", path)?.state != "empty" {
            return Err(Error::Denied);
        }
        self.clear(path).map_err(|_| Error::Storage)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_endpoints() {
        assert!(check_server("https://ai.calvino.top").is_ok());
        assert!(check_server("https://1234567890abcdef12345678.preview.calvino.top").is_ok());
        for url in [
            "http://ai.calvino.top",
            "https://ai.calvino.top@elsewhere.test",
            "https://a.preview.calvino.top",
            "https://ai.calvino.top/redirect",
            "https://ai.calvino.top:9000",
        ] {
            assert!(check_server(url).is_err())
        }
    }
    #[test]
    fn rejects_bad_inputs_before_network() {
        let dir = env::temp_dir();
        for code in ["", "personal.x", "private_a.aaa"] {
            assert!(Machine::claim("https://ai.calvino.top", "node", code, &dir).is_err())
        }
        assert!(check_workdir(&dir.join("definitely-missing-calvino-dir-99999")).is_err());
    }
    #[test]
    fn credentials_never_overwrite_other_bindings() {
        let file = env::temp_dir().join(format!("calvino-{}-test", std::process::id()));
        let machine = Machine {
            identity: Identity {
                server: "https://ai.calvino.top".into(),
                id: format!("private_{}", "a".repeat(36)),
                token: "b".repeat(64),
                workdir: Some("/tmp".into()),
            },
            http: agent(),
        };
        machine.save(&file).unwrap();
        #[cfg(windows)]
        assert!(
            !fs::read(&file)
                .unwrap()
                .windows(64)
                .any(|w| w == machine.identity.token.as_bytes())
        );
        #[cfg(unix)]
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert!(machine.save(&file).is_err());
        assert_eq!(
            Machine::load(&file).unwrap().fingerprint(),
            machine.fingerprint()
        );
        #[cfg(unix)]
        {
            fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(Machine::load(&file).is_err());
        }
        machine
            .clear(&file)
            .unwrap_or_else(|_| fs::remove_file(&file).unwrap());
        assert!(!file.exists())
    }
}
