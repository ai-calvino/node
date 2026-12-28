//! Explicit, per-user startup. Pin each registration to the approved binding.
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

use calvino_node::Machine;
use std::{
    env,
    fs::{File, OpenOptions},
    path::Path,
    thread::sleep,
    time::Duration,
};

pub fn runner_lock(identity: &Path) -> Result<Option<File>, String> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(identity.with_file_name("heartbeat.lock"))
        .map_err(|_| "无法打开本机心跳锁")?;
    // A concurrent status probe briefly takes the same lock. Retry before
    // deciding that another long-lived runner is already active.
    let attempt = file.try_lock().or_else(|error| match error {
        std::fs::TryLockError::WouldBlock => {
            sleep(Duration::from_millis(20));
            file.try_lock()
        }
        other => Err(other),
    });
    match attempt {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(_) => Err("无法锁定本机心跳进程".into()),
    }
}

pub fn manage(action: &str, path: &Path) -> Result<(), String> {
    match action {
        "install" => {
            let machine = Machine::load(path)?;
            if platform::registered()? {
                return Err(
                    "已配置自启动。如需更新，请先执行 calvino node service uninstall".into(),
                );
            }
            if runner_lock(path)?.is_none() {
                return Err("已在发送心跳，请先停止当前进程".into());
            }
            let exe = env::current_exe().map_err(|_| "无法获取当前程序路径")?;
            let exe = exe.to_str().ok_or("程序路径必须是有效的 Unicode")?;
            if exe.chars().any(char::is_control) {
                return Err("程序路径不能包含控制字符".into());
            }
            platform::install(exe, &machine.fingerprint())?;
            println!(
                "已为当前用户配置登录自启动，绑定指纹 {}。",
                machine.fingerprint()
            );
            println!("程序路径 {exe}。请勿移动或删除此文件。");
            for _ in 0..30 {
                if runner_lock(path)?.is_none() {
                    println!("本机心跳进程已启动。使用 calvino node status 查看服务端状态。");
                    return Ok(());
                }
                sleep(Duration::from_millis(100));
            }
            return Err("自启动已配置，但未检测到心跳进程。请检查用户会话及绑定状态。".into());
        }
        "uninstall" => {
            if platform::registered()? {
                platform::uninstall()?;
            }
            println!("已取消登录自启动。保留机器绑定，前台进程需单独停止。");
        }
        "status" => {
            println!(
                "登录自启动配置 {}\n本机心跳进程 {}",
                if platform::registered()? {
                    "已安装"
                } else {
                    "未安装"
                },
                if runner_lock(path)?.is_none() {
                    "运行中"
                } else {
                    "未运行"
                }
            );
        }
        _ => return Err(super::HELP.into()),
    }
    Ok(())
}

pub fn background(path: &Path, fingerprint: &str) -> Result<(), String> {
    #[cfg(windows)]
    windows::detach();
    if !path.try_exists().map_err(|_| "无法检查机器凭据")? {
        return Ok(());
    }
    let machine = Machine::load(path)?;
    if machine.fingerprint() != fingerprint {
        return Ok(());
    }
    let Some(_lock) = runner_lock(path)? else {
        return Ok(());
    };
    #[cfg(windows)]
    if !windows::matches_registration(fingerprint)? {
        return Ok(());
    }
    super::handle(super::maintain(&machine, path, true))
}

pub fn wait_secs(
    machine: &Machine,
    path: &Path,
    background: bool,
    seconds: u64,
) -> Result<bool, String> {
    for _ in 0..seconds {
        sleep(Duration::from_secs(1));
        if !path.try_exists().map_err(|_| "无法检查机器凭据")? {
            return Ok(false);
        }
        #[cfg(windows)]
        if background && !windows::matches_registration(&machine.fingerprint())? {
            return Ok(false);
        }
    }
    #[cfg(unix)]
    let _ = background;
    Ok(Machine::load(path)?.fingerprint() == machine.fingerprint())
}

#[test]
fn runner_is_exclusive_until_the_handle_closes() {
    let dir = env::temp_dir().join(format!("calvino-runner-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let identity = dir.join("identity");
    let guard = runner_lock(&identity).unwrap().unwrap();
    assert!(runner_lock(&identity).unwrap().is_none());
    drop(guard);
    assert!(runner_lock(&identity).unwrap().is_some());
    std::fs::remove_dir_all(dir).unwrap();
}
