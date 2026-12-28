use calvino_node::{self as machine, Error, Machine};
use std::{
    env,
    io::{self, IsTerminal, Write},
    process::ExitCode,
};
use std::{
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};

const HELP: &str = "Calvino Node · Linux / Windows / macOS
  calvino node join --server https://<host> [--name NAME] [--once]
  calvino node run
  calvino node status
  calvino node leave
在空间设置 → 运行环境获取一次性配对码。join 默认在前台保持在线。
--once 完成绑定后退出，适合使用 systemd 的主机。";

fn join(args: &[String]) -> Result<(), String> {
    let mut server = None;
    let mut name = format!("{}-{}", env::consts::OS, env::consts::ARCH);
    let mut once = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--server" if server.is_none() => {
                server = Some(args.next().ok_or(HELP)?.trim_end_matches('/'))
            }
            "--name" => name = args.next().ok_or(HELP)?.to_owned(),
            "--once" => once = true,
            _ => return Err(HELP.into()),
        }
    }
    let server = server.ok_or("请使用空间设置提供的 --server 地址")?;
    machine::check_server(server)?;
    let path = machine::identity_path()?;
    if path.exists() {
        return Err("此账号已有机器绑定，请先运行 calvino node status 或 leave".into());
    }
    eprintln!("目标服务 {server}，名称 {name}。仅配对并发送在线心跳，不上传文件。");
    let mut input = String::new();
    if io::stdin().is_terminal() {
        input = rpassword::prompt_password("粘贴网页提供的一次性配对码（输入不回显） ")
            .map_err(|_| "无法读取配对码")?;
    } else {
        io::stdin()
            .read_line(&mut input)
            .map_err(|_| "无法读取配对码")?;
    }
    let (machine, space) = Machine::claim(server, &name, input.trim())?;
    println!(
        "请核对空间 {space:?} 和机器指纹 {}。确认无误后在网页批准。",
        machine.fingerprint()
    );
    print!("同意将本机绑定到此空间？输入 yes 继续 ");
    io::stdout().flush().map_err(|_| "终端不可写")?;
    input.clear();
    if io::stdin().read_line(&mut input).is_err() || input.trim() != "yes" {
        let _ = machine.cancel();
        return Err("已取消本次接入".into());
    }
    let start = Instant::now();
    while !machine.activate(&path)? {
        if start.elapsed() > Duration::from_secs(300) {
            return Err("配对超时，请重新生成配对码".into());
        }
        sleep(Duration::from_secs(3))
    }
    println!("机器已上线。");
    if once {
        return Ok(());
    }
    println!("正在前台发送心跳，按 Ctrl+C 停止。下次运行 calvino node run 可恢复连接。");
    sleep(Duration::from_secs(25));
    handle(maintain(&machine, &path))
}

fn maintain(machine: &Machine, path: &Path) -> Result<(), Error> {
    loop {
        match machine.heartbeat(path) {
            Ok(()) => {}
            Err(Error::Unavailable) => eprintln!("暂时无法连接，稍后重试。"),
            Err(e) => return Err(e),
        }
        sleep(Duration::from_secs(25));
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
    if args.is_empty()
        || matches!(args[0].as_str(), "help" | "--help" | "-h")
        || (args[0] == "node" && (args.len() == 1 || args[1] == "--help"))
    {
        println!("{HELP}");
        return Ok(());
    }
    if args[0] != "node" || args.len() < 2 {
        return Err(HELP.into());
    }
    if args[1] == "join" {
        return join(&args[2..]);
    }
    if args.len() != 2 {
        return Err(HELP.into());
    }
    let path = machine::identity_path()?;
    let machine = Machine::load(&path)?;
    handle(match args[1].as_str() {
        "run" => maintain(&machine, &path),
        "status" => machine.status(&path).map(|reply| {
            println!(
                "服务 {}\n空间 {:?}\n机器 {:?}\n指纹 {}\n状态 {}",
                machine.server(),
                reply.space.unwrap_or_default(),
                reply.name.unwrap_or_default(),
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
