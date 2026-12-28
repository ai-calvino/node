use std::{
    env,
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(not(target_os = "macos"))]
use linux as native;
#[cfg(target_os = "macos")]
use mac as native;

fn config() -> Result<PathBuf, String> {
    let home = PathBuf::from(env::var_os("HOME").ok_or("缺少 HOME")?);
    Ok(native::config(&home))
}

pub fn registered() -> Result<bool, String> {
    let path = config()?;
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Ok(info) if info.is_file() && info.len() <= 16384 => {}
        _ => return Err(format!("无法安全访问 {}", path.display())),
    }
    let content = fs::read_to_string(&path).map_err(|_| "无法读取自启动配置")?;
    if !content.starts_with(native::HEADER) {
        return Err(format!("已有其他配置，请手动检查 {}", path.display()));
    }
    Ok(true)
}

pub fn install(exe: &str, fingerprint: &str) -> Result<(), String> {
    let path = config()?;
    let content = native::render(exe, fingerprint);
    native::preflight()?;
    fs::create_dir_all(path.parent().unwrap()).map_err(|_| "无法创建自启动目录")?;
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .map_err(|_| "无法新建自启动配置")?;
    if file
        .write_all(content.as_bytes())
        .and_then(|_| file.sync_all())
        .is_err()
    {
        let _ = fs::remove_file(&path);
        return Err("写入自启动配置失败".into());
    }
    if let Err(e) = native::start(&path) {
        if native::stop(&path).is_ok() {
            remove(&path)?;
        } else {
            return Err(format!(
                "{e}。清理失败，请检查用户会话后运行 calvino node service uninstall"
            ));
        }
        return Err(e);
    }
    Ok(())
}

fn remove(path: &Path) -> Result<(), String> {
    fs::remove_file(path).map_err(|_| "无法删除自启动配置")?;
    native::reload()
}

pub fn uninstall() -> Result<(), String> {
    let path = config()?;
    native::stop(&path)?;
    remove(&path)
}

fn run(cmd: &mut Command) -> Result<(), String> {
    if cmd.status().is_ok_and(|s| s.success()) {
        Ok(())
    } else {
        Err(format!(
            "无法执行 {}，请检查当前用户会话",
            cmd.get_program().to_string_lossy()
        ))
    }
}

#[cfg(not(target_os = "macos"))]
mod linux {
    use super::*;
    pub const HEADER: &str = "# Managed by calvino node service\n";
    const UNIT: &str = "calvino-node.service";

    pub fn config(home: &Path) -> PathBuf {
        env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"))
            .join("systemd/user")
            .join(UNIT)
    }
    pub fn render(exe: &str, fingerprint: &str) -> String {
        // ExecStart uses systemd quoting and specifier expansion, never a shell.
        let exe = exe
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$");
        let unit = include_str!("../../systemd/calvino-node.service").replace(
            "%h/.local/bin/calvino node run",
            &format!("\"{exe}\" node run --background {fingerprint}"),
        );
        format!("{HEADER}{unit}")
    }
    fn systemctl() -> Command {
        let mut cmd = Command::new("systemctl");
        cmd.arg("--user");
        cmd
    }
    pub fn reload() -> Result<(), String> {
        run(systemctl().arg("daemon-reload"))
    }
    pub fn preflight() -> Result<(), String> {
        let state = systemctl()
            .args(["show", UNIT, "--property=LoadState", "--value"])
            .output()
            .map_err(|_| "无法执行 systemctl，请检查用户会话")?;
        if !state.status.success() {
            return Err("无法连接 systemd 用户管理器，请在登录会话中运行".into());
        }
        if state.stdout.trim_ascii() != b"not-found" {
            return Err("systemd 已加载同名服务，请先检查现有配置".into());
        }
        Ok(())
    }
    pub fn start(_: &Path) -> Result<(), String> {
        reload()?;
        run(systemctl().args(["enable", "--now", UNIT]))
    }
    pub fn stop(_: &Path) -> Result<(), String> {
        run(systemctl().args(["disable", "--now", UNIT]))
    }

    #[test]
    fn quotes_systemd_path() {
        let unit = render("/tmp/a b%h$\"\\/calvino", "0123456789abcdef");
        assert!(unit.contains(
            r#"ExecStart="/tmp/a b%%h$$\"\\/calvino" node run --background 0123456789abcdef"#
        ));
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    pub const HEADER: &str = "<!-- Managed by calvino node service -->\n";
    const LABEL: &str = "top.calvino.node";
    pub fn config(home: &Path) -> PathBuf {
        home.join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist"))
    }
    pub fn render(exe: &str, fingerprint: &str) -> String {
        let exe = exe
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        format!(
            r#"{HEADER}<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exe}</string><string>node</string><string>run</string>
    <string>--background</string><string>{fingerprint}</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ThrottleInterval</key><integer>30</integer>
</dict>
</plist>
"#
        )
    }
    fn domain() -> Result<String, String> {
        let output = Command::new("/usr/bin/id")
            .arg("-u")
            .output()
            .map_err(|_| "无法获取用户 ID")?;
        let uid = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse::<u32>()
            .map_err(|_| "无效用户 ID")?;
        Ok(format!("gui/{uid}"))
    }
    pub fn reload() -> Result<(), String> {
        Ok(())
    }
    pub fn preflight() -> Result<(), String> {
        let domain = domain()?;
        run(Command::new("/bin/launchctl")
            .args(["print", &domain])
            .stdout(std::process::Stdio::null()))?;
        if Command::new("/bin/launchctl")
            .args(["print", &format!("{domain}/{LABEL}")])
            .output()
            .is_ok_and(|r| r.status.success())
        {
            return Err("已有同名 LaunchAgent，请先检查现有登录项".into());
        }
        Ok(())
    }
    pub fn start(path: &Path) -> Result<(), String> {
        run(Command::new("/bin/launchctl")
            .args(["bootstrap", &domain()?])
            .arg(path))
    }
    pub fn stop(_: &Path) -> Result<(), String> {
        let target = format!("{}/{LABEL}", domain()?);
        let result = Command::new("/bin/launchctl")
            .args(["print", &target])
            .output()
            .map_err(|_| "无法检查登录项")?;
        if result.status.success() {
            run(Command::new("/bin/launchctl").args(["bootout", &target]))?;
        }
        Ok(())
    }
    #[test]
    fn escapes_plist_path() {
        let plist = render("/tmp/a & <b>/calvino", "0123456789abcdef");
        assert!(plist.contains("<string>/tmp/a &amp; &lt;b&gt;/calvino</string>"));
        let mut child = Command::new("/usr/bin/plutil")
            .args(["-lint", "-"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(plist.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }
}
