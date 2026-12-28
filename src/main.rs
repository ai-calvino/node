mod service;
use calvino_node::{self as machine, Error, Machine};
use std::{
    env,
    io::{self, IsTerminal, Write},
    process::ExitCode,
};
use std::{
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant},
};

const HELP: &str = "Calvino Node · Linux / Windows / macOS
  calvino node join --server https://<host> [--workdir DIR] [--name NAME] [--once]
  calvino node run
  calvino node status [--json]
  calvino node service install|status|uninstall
  calvino node leave
  calvino --version
在「共用电脑」空间的「空间设置 → 运行环境」获取一次性配对码。
默认使用当前目录作为工作目录，可用 --workdir 指定。join 默认在前台保持在线。
--once 完成绑定后退出。可随后用 service install 在当前用户登录时启动心跳。";

fn join(args: &[&str]) -> Result<(), String> {
    let mut server = None;
    let mut name = None;
    let mut workdir: Option<PathBuf> = None;
    let mut once = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().filter(|v| !v.starts_with('-')).ok_or(HELP);
        match *arg {
            "--server" if server.is_none() => server = Some(value()?.trim_end_matches('/')),
            "--name" if name.is_none() => name = Some((*value()?).to_owned()),
            "--workdir" if workdir.is_none() => workdir = Some(PathBuf::from(*value()?)),
            "--once" if !once => once = true,
            _ => return Err(HELP.into()),
        }
    }
    let server = server.ok_or("请使用空间设置提供的 --server 地址")?;
    let name = name.unwrap_or_else(|| format!("{}-{}", env::consts::OS, env::consts::ARCH));
    let workdir_path = match workdir {
        Some(dir) => dir,
        None => env::current_dir().map_err(|_| "无法读取当前工作目录，请通过 --workdir 指定")?,
    };
    let workdir_text = machine::check_workdir(&workdir_path)?;
    machine::check_name(&name)?;
    machine::check_server(server)?;
    let path = machine::identity_path()?;
    if path.exists() {
        return Err("此账号已有机器绑定，请先运行 calvino node status 或 leave".into());
    }
    eprintln!("目标服务 {server}，名称 {name}，工作目录 {workdir_text}。");
    let mut input = String::new();
    if io::stdin().is_terminal() {
        input = rpassword::prompt_password("粘贴网页提供的一次性配对码（输入不回显） ")
            .map_err(|_| "无法读取配对码")?;
    } else {
        io::stdin()
            .read_line(&mut input)
            .map_err(|_| "无法读取配对码")?;
    }
    let (machine, space) = Machine::claim(server, &name, input.trim(), Path::new(&workdir_text))?;
    println!(
        "请核对空间 {space:?}、工作目录 {workdir_text:?} 和机器指纹 {}。确认无误后在网页批准。",
        machine.fingerprint()
    );
    println!(
        "注意：「共用电脑」模式无沙箱隔离。本机当前用户环境、已登录 CLI 与上述工作目录将供该空间成员共用。"
    );
    print!("确认知晓风险并将本机绑定到此空间？输入 yes 继续 ");
    io::stdout().flush().map_err(|_| "终端不可写")?;
    input.clear();
    if io::stdin().read_line(&mut input).is_err() || input.trim() != "yes" {
        let _ = machine.cancel();
        return Err("已取消本次接入".into());
    }
    println!("正在等待网页管理员确认指纹…");
    let start = Instant::now();
    while !machine.activate(&path)? {
        if start.elapsed() > Duration::from_secs(300) {
            let _ = machine.cancel();
            return Err("配对超时，请重新生成配对码".into());
        }
        sleep(Duration::from_secs(3))
    }
    println!("机器已上线。");
    if once {
        return Ok(());
    }
    println!(
        "正在前台保持在线并等待空间任务，按 Ctrl+C 停止。下次运行 calvino node run 可恢复连接。"
    );
    foreground(&machine, &path, true)
}

fn foreground(machine: &Machine, path: &Path, just_joined: bool) -> Result<(), String> {
    let _lock = service::runner_lock(path)?
        .ok_or("已有心跳进程运行，请使用 calvino node service status 检查")?;
    if just_joined && !service::wait_secs(machine, path, false, 3)? {
        return Ok(());
    }
    handle(maintain(machine, path, false))
}

fn maintain(machine: &Machine, path: &Path, background: bool) -> Result<(), Error> {
    loop {
        let mut backoff = 3;
        match machine.poll_task(path) {
            Ok(Some(task)) => {
                eprintln!(
                    "收到空间任务 {}（{}），开始在工作目录执行…",
                    task.run, task.engine
                );
                let outcome = machine::runner::execute(machine, path, &task)?;
                if let Err(e) = machine.finish_task(path, &task.run, &outcome) {
                    if matches!(e, Error::Revoked) {
                        return Err(e);
                    }
                    eprintln!("回传任务结果失败，稍后重试状态同步。");
                }
                continue;
            }
            Ok(None) => {}
            Err(Error::Unavailable) => {
                eprintln!("暂时无法连接，稍后重试。");
                backoff = 5;
            }
            Err(e) => return Err(e),
        }
        if !service::wait_secs(machine, path, background, backoff).map_err(|_| Error::Storage)? {
            return Ok(());
        }
    }
}

fn handle(result: Result<(), Error>) -> Result<(), String> {
    match result {
        Ok(()) => Ok(()),
        Err(Error::Revoked) => {
            println!("机器已失去授权，已清除本机凭据。");
            Ok(())
        }
        Err(e) => Err(e.description()),
    }
}

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    if matches!(
        args.as_slice(),
        ["--version" | "-V"] | ["node", "--version"]
    ) {
        println!(
            "calvino {} ({} {})",
            env!("CARGO_PKG_VERSION"),
            env::consts::OS,
            env::consts::ARCH
        );
        return Ok(());
    }
    if matches!(
        args.as_slice(),
        [] | ["node" | "help" | "--help" | "-h"]
            | ["node", "help" | "-h" | "--help"]
            | [
                "node",
                "join" | "status" | "service" | "run" | "leave",
                "-h" | "--help"
            ]
    ) {
        println!("{HELP}");
        return Ok(());
    }
    if args[0] != "node" || args.len() < 2 {
        return Err(HELP.into());
    }
    if args[1] == "join" {
        return join(&args[2..]);
    }
    match args.as_slice() {
        [_, "service", action @ ("install" | "status" | "uninstall")] => {
            return service::manage(action, &machine::identity_path()?);
        }
        [_, "run", "--background", fingerprint] => {
            return service::background(&machine::identity_path()?, fingerprint);
        }
        [_, "run" | "leave" | "status"] | [_, "status", "--json"] => {}
        _ => return Err(HELP.into()),
    }
    let path = machine::identity_path()?;
    let machine = Machine::load(&path)?;
    handle(match args[1] {
        "run" => return foreground(&machine, &path, false),
        "status" if args.len() == 3 => {
            let result = machine.status(&path);
            match result {
                Ok(reply) => println!(
                    "{}",
                    serde_json::json!({
                        "server": machine.server(), "space": reply.space, "name": reply.name,
                        "workdir": reply.workdir.as_deref().or(machine.workdir()),
                        "fingerprint": machine.fingerprint(), "state": reply.state,
                        "lastSeen": reply.last_seen
                    })
                ),
                Err(Error::Revoked) => println!("{}", serde_json::json!({"state":"revoked"})),
                Err(e) => return Err(e.description()),
            }
            Ok(())
        }
        "status" => machine.status(&path).map(|reply| {
            println!(
                "服务 {}\n空间 {:?}\n机器 {:?}\n目录 {:?}\n指纹 {}\n状态 {}",
                machine.server(),
                reply.space.unwrap_or_default(),
                reply.name.unwrap_or_default(),
                reply
                    .workdir
                    .as_deref()
                    .or(machine.workdir())
                    .unwrap_or_default(),
                machine.fingerprint(),
                reply.state
            );
        }),
        "leave" => machine
            .leave(&path)
            .map(|_| println!("已解绑并清除本机凭据。")),
        _ => return Err(HELP.into()),
    })
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
