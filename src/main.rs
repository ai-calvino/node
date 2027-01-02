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
  calvino login [--space SPACE] [--workdir DIR] [--name NAME] [--no-browser] [--once] [--server URL]
  calvino node join --server https://<host> [--workdir DIR] [--name NAME] [--once]
  calvino node run
  calvino node status [--json]
  calvino node service install|status|uninstall
  calvino node leave
  calvino --version
login 登录并创建新的「共用电脑」空间，登录账号为所有者，无需配对码。
join 用于接入已有空间，在「空间设置 → 运行环境」获取一次性配对码。
默认使用当前目录作为工作目录，可用 --workdir 指定。join 默认在前台保持在线。
--once 完成绑定后退出。可随后用 service install 在当前用户登录时启动心跳。";

fn open_browser(url: &str) {
    use std::process::{Command, Stdio};
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("/usr/bin/open");
    #[cfg(windows)]
    let mut cmd = {
        let mut cmd = Command::new("rundll32.exe");
        cmd.arg("url.dll,FileProtocolHandler");
        cmd
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = Command::new("xdg-open");
    if let Ok(mut child) = cmd
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        std::thread::spawn(move || child.wait());
    }
}

fn confirm() -> bool {
    let mut input = String::new();
    io::stdout().flush().is_ok()
        && io::stdin().read_line(&mut input).is_ok()
        && input.trim() == "yes"
}

fn login(
    server: &str,
    name: &str,
    label: &str,
    workdir: &str,
    browser: bool,
) -> Result<(Machine, String), String> {
    let request = machine::login::Login::start(server, name, label, Path::new(workdir))?;
    println!("新空间 {label:?}，机器指纹 {}。", request.fingerprint());
    println!(
        "请在浏览器中登录。链接 5 分钟内有效，仅限本人使用，请勿转发。\n{}",
        request.url()
    );
    if browser && io::stdin().is_terminal() {
        open_browser(&request.url());
    }
    let start = Instant::now();
    let owner = loop {
        if start.elapsed() >= Duration::from_secs(300) {
            return Err("登录超时，请重新运行 calvino login".into());
        }
        if let Some(owner) = request.owner()? {
            break owner;
        }
        sleep(Duration::from_secs(3));
    };
    println!("所有者 {owner:?}，新空间 {label:?}，工作目录 {workdir:?}。");
    println!("共用电脑无沙箱隔离。受邀成员可使用本机用户环境、已登录的 CLI 和上述目录。");
    print!("确认账号无误并创建空间？输入 yes 继续 ");
    if !confirm() {
        let _ = request.cancel();
        return Err("已取消，未创建空间".into());
    }
    request.create()
}

fn enroll(args: &[&str], create: bool) -> Result<(), String> {
    let mut server = None;
    let mut name = None;
    let mut workdir: Option<PathBuf> = None;
    let mut once = false;
    let mut space = None;
    let mut browser = true;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().filter(|v| !v.starts_with('-')).ok_or(HELP);
        match *arg {
            "--server" if server.is_none() => server = Some(value()?.trim_end_matches('/')),
            "--name" if name.is_none() => name = Some((*value()?).to_owned()),
            "--workdir" if workdir.is_none() => workdir = Some(PathBuf::from(*value()?)),
            "--once" if !once => once = true,
            "--space" if create && space.is_none() => space = Some(value()?.trim()),
            "--no-browser" if create && browser => browser = false,
            _ => return Err(HELP.into()),
        }
    }
    let server = if create {
        server.unwrap_or("https://ai.calvino.top")
    } else {
        server.ok_or("请使用空间设置提供的 --server 地址")?
    };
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
    let (machine, members) = if create {
        let default_label = format!("共用电脑 · {}", name.chars().take(32).collect::<String>());
        let (machine, members) = login(
            server,
            &name,
            space.unwrap_or(&default_label),
            &workdir_text,
            browser,
        )?;
        (machine, Some(members))
    } else {
        (join(server, &name, &workdir_text)?, None)
    };
    let start = Instant::now();
    while !machine.activate(&path)? {
        if start.elapsed() > Duration::from_secs(300) {
            let _ = machine.cancel();
            return Err("接入超时，请检查网页中的空间状态".into());
        }
        sleep(Duration::from_secs(3))
    }
    println!("机器已上线。");
    if let Some(url) = members {
        println!("空间已创建。打开成员页邀请信任的人：{url}");
    }
    if once {
        return Ok(());
    }
    println!(
        "正在前台保持在线并等待空间任务，按 Ctrl+C 停止。下次运行 calvino node run 可恢复连接。"
    );
    foreground(&machine, &path, true)
}

fn join(server: &str, name: &str, workdir_text: &str) -> Result<Machine, String> {
    let mut input = String::new();
    if io::stdin().is_terminal() {
        input = rpassword::prompt_password("粘贴网页提供的一次性配对码（输入不回显） ")
            .map_err(|_| "无法读取配对码")?;
    } else {
        io::stdin()
            .read_line(&mut input)
            .map_err(|_| "无法读取配对码")?;
    }
    let (machine, space) = Machine::claim(server, name, input.trim(), Path::new(workdir_text))?;
    println!(
        "请核对空间 {space:?}、工作目录 {workdir_text:?} 和机器指纹 {}。确认无误后在网页批准。",
        machine.fingerprint()
    );
    println!(
        "注意：「共用电脑」模式无沙箱隔离。本机当前用户环境、已登录 CLI 与上述工作目录将供该空间成员共用。"
    );
    print!("确认知晓风险并将本机绑定到此空间？输入 yes 继续 ");
    if !confirm() {
        let _ = machine.cancel();
        return Err("已取消本次接入".into());
    }
    println!("正在等待网页管理员确认指纹…");
    Ok(machine)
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
            | ["login", "-h" | "--help"]
            | ["node", "help" | "-h" | "--help"]
            | [
                "node",
                "login" | "join" | "status" | "service" | "run" | "leave",
                "-h" | "--help"
            ]
    ) {
        println!("{HELP}");
        return Ok(());
    }
    if args[0] == "login" {
        return enroll(&args[1..], true);
    }
    if args[0] != "node" || args.len() < 2 {
        return Err(HELP.into());
    }
    if matches!(args[1], "join" | "login") {
        return enroll(&args[2..], args[1] == "login");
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
