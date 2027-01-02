//! Single-use browser authorization for a new shared-computer space.
use super::{Identity, Machine, agent, check_name, check_server, check_workdir, valid_room};
use serde::Deserialize;
use serde_json::json;
use std::{io::Read, path::Path};

pub struct Login {
    token: String,
    http: ureq::Agent,
    server: String,
    request: String,
    workdir: String,
}

#[derive(Deserialize)]
struct Response {
    state: String,
    request: Option<String>,
    id: Option<String>,
    owner: Option<String>,
    account: Option<String>,
    fingerprint: Option<String>,
}

impl Login {
    pub fn start(server: &str, name: &str, label: &str, workdir: &Path) -> Result<Self, String> {
        check_server(server)?;
        check_name(name)?;
        if label.trim().is_empty()
            || label.encode_utf16().count() > 40
            || label.chars().any(char::is_control)
        {
            return Err("空间名称须为 1 到 40 个字符".into());
        }
        let mut login = Self {
            token: super::new_token()?,
            http: agent(),
            server: server.into(),
            request: String::new(),
            workdir: check_workdir(workdir)?,
        };
        let response = login
            .post(json!({"op":"start","machine":name,"label":label,"workdir":login.workdir}))?;
        let id = response.request.ok_or("登录请求无效")?;
        if response.state != "waiting"
            || id.len() != 62
            || id.as_bytes()[13] != b'-'
            || !id.as_bytes()[..13].iter().all(u8::is_ascii_digit)
            || !id.as_bytes()[14..].iter().all(u8::is_ascii_hexdigit)
        {
            return Err("登录链接无效".into());
        }
        login.request = id;
        Ok(login)
    }

    pub fn url(&self) -> String {
        format!("{}/node/login/{}", self.server, self.request)
    }

    pub fn fingerprint(&self) -> String {
        super::fingerprint(&self.token)
    }

    fn post(&self, body: serde_json::Value) -> Result<Response, String> {
        let request = self
            .http
            .post(&format!("{}/api/family/login", self.server))
            .set("Authorization", &format!("Bearer {}", self.token));
        let mut result = request.clone().send_json(&body);
        // The server stores the created room against this request, so a lost
        // response can be retried without allocating another space.
        if matches!(body["op"].as_str(), Some("create" | "status"))
            && matches!(
                result,
                Err(ureq::Error::Transport(_) | ureq::Error::Status(500..=599, _))
            )
        {
            std::thread::sleep(std::time::Duration::from_secs(1));
            result = request.send_json(&body);
        }
        match result {
            Ok(r) if r.status() == 200 => serde_json::from_reader(r.into_reader().take(4096))
                .map_err(|_| "登录服务响应无效".into()),
            Err(ureq::Error::Status(410, _)) => {
                Err("登录链接已失效，请重新运行 calvino login".into())
            }
            Err(ureq::Error::Status(409, _)) => Err("无法创建空间，请检查账号的空间名额".into()),
            Err(ureq::Error::Status(429, _)) => Err("登录请求过于频繁，请稍后重试".into()),
            Err(ureq::Error::Status(404, _)) => Err("当前站点暂未开放 CLI 登录".into()),
            Err(ureq::Error::Transport(_) | ureq::Error::Status(500..=599, _)) => {
                Err("暂时无法连接登录服务".into())
            }
            _ => Err("登录请求被拒绝".into()),
        }
    }

    pub fn owner(&self) -> Result<Option<String>, String> {
        let r = self.post(json!({"op":"status","request":self.request}))?;
        match r.state.as_str() {
            "waiting" => Ok(None),
            "authorized" => Ok(Some(format!(
                "{} · {}",
                r.owner.ok_or("缺少账号名称")?,
                r.account.ok_or("缺少账号标识")?
            ))),
            _ => Err("未知登录状态".into()),
        }
    }

    pub fn cancel(&self) -> Result<(), String> {
        self.post(json!({"op":"cancel","request":self.request}))
            .map(|_| ())
    }

    /// Call only after the local operator confirms the signed-in owner and workdir.
    pub fn create(self) -> Result<(Machine, String), String> {
        let r = self.post(json!({"op":"create","request":self.request,"ack":true}))?;
        let id = r.id.filter(|id| valid_room(id)).ok_or("空间标识无效")?;
        if r.state != "created" || r.fingerprint.as_deref() != Some(&self.fingerprint()) {
            return Err("机器指纹不匹配".into());
        }
        let members = format!("{}/s/{id}/settings/members", self.server);
        Ok((
            Machine {
                identity: Identity {
                    server: self.server,
                    token: self.token,
                    id,
                    workdir: Some(self.workdir),
                },
                http: self.http,
            },
            members,
        ))
    }
}
