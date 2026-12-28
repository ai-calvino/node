mod machine;
use machine::{Machine, Mode};
use std::{
    env,
    io::{self, IsTerminal, Write},
    process::ExitCode,
};

const HELP: &str = "Calvino Node · Linux
  calvino node join --server https://<host> [--name NAME] [--once]
  calvino node run
  calvino node status
  calvino node leave
在空间设置 → 运行环境获取一次性配对码。join 默认在前台保持在线。
--once 完成绑定后退出，适合使用 systemd 的主机。";

fn join(args: &[String]) -> Result<(), String> {
    let mut server = None;
    let mut name = format!("linux-{}", env::consts::ARCH);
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
        let _ = machine.request("leave");
        return Err("已取消本次接入".into());
    }
    machine.activate(&path, once)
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
    let mode = match args[1].as_str() {
        "run" => Mode::Run,
        "status" => Mode::Status,
        "leave" => Mode::Leave,
        _ => return Err(HELP.into()),
    };
    let path = machine::identity_path()?;
    Machine::load(&path)?.execute(mode, &path)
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
