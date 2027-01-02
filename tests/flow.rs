//! Exercise native credential storage and the CLI against a disposable loopback endpoint.
#![cfg(debug_assertions)]

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[test]
fn pair_reload_revoke() {
    exercise(false);
}

#[test]
fn login_create_reload_revoke() {
    exercise(true);
}

fn exercise(login: bool) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", server.local_addr().unwrap());
    let home = std::env::temp_dir().join(format!("calvino-flow-{}-{login}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let id = format!("private_{}", "a".repeat(36));
    let code = format!("{}.{}", id, "c".repeat(64));
    let mock = thread::spawn(move || {
        server.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(25);
        let mut token = None;
        let mut workdir: Option<String> = None;
        let login_request = format!("1700000000000-{}", "f".repeat(48));
        let enrollment: &[(&str, &str)] = if login {
            &[
                ("start", "waiting"),
                ("status", "authorized"),
                ("create", "created"),
            ]
        } else {
            &[("claim", "claimed")]
        };
        for (op, state) in enrollment.iter().copied().chain([
            ("status", "approved"),
            ("heartbeat", "online"),
            ("status", "online"),
            ("status", "online"),
            ("pollTask", "revoked"),
        ]) {
            let mut stream = loop {
                if let Ok((s, _)) = server.accept() {
                    break s;
                }
                assert!(Instant::now() < deadline, "timeout waiting for {op}");
                thread::sleep(Duration::from_millis(10));
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut first_line = String::new();
            reader.read_line(&mut first_line).unwrap();
            let signing_in = matches!(state, "waiting" | "authorized" | "created");
            let endpoint = if signing_in { "login" } else { "node" };
            assert!(first_line.starts_with(&format!("POST /api/family/{endpoint} ")));
            let mut length = 0;
            let mut auth = String::new();
            for line in reader.by_ref().lines() {
                let line = line.unwrap();
                if line.is_empty() {
                    break;
                }
                if let Some((k, v)) = line.split_once(':') {
                    match k.to_ascii_lowercase().as_str() {
                        "content-length" => length = v.trim().parse::<usize>().unwrap(),
                        "authorization" => {
                            auth = v.trim().strip_prefix("Bearer ").unwrap().to_owned()
                        }
                        _ => {}
                    }
                }
            }
            assert_eq!(auth.len(), 64);
            assert_eq!(token.get_or_insert_with(|| auth.clone()), &auth);
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let request: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["op"], op);
            if !signing_in {
                assert_eq!(request["id"], id);
            } else if op == "start" {
                assert_eq!(request["label"], "Demo");
                assert_eq!(request["machine"], "demo");
            } else {
                assert_eq!(request["request"], login_request);
                if op == "create" {
                    assert_eq!(request["ack"], true);
                    assert!(request.get("owner").is_none());
                }
            }
            if matches!(op, "claim" | "start") {
                workdir = request["workdir"].as_str().map(str::to_owned);
                assert!(workdir.as_deref().is_some_and(|w| !w.is_empty()));
            }
            let hash = format!("{:x}", Sha256::digest(auth.as_bytes()));
            let (status, reply) = if state == "revoked" {
                ("403 Forbidden", json!({"status":403}))
            } else if signing_in {
                let response = match state {
                    "waiting" => json!({"state":state, "request":login_request}),
                    "authorized" => {
                        json!({"state":state, "owner":"Test Owner", "account":"123456789abc"})
                    }
                    _ => json!({"state":state,"id":id,"fingerprint":&hash[..16]}),
                };
                ("200 OK", response)
            } else {
                (
                    "200 OK",
                    json!({"state":state,"space":"Demo","name":"demo","workdir":workdir,"fingerprint":&hash[..16],"lastSeen":12345}),
                )
            };
            let body = reply.to_string();
            write!(stream,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
    });
    let invoke = |args: &[&str], input: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_calvino"));
        if args.first() != Some(&"login") {
            cmd.arg("node");
        }
        let mut child = cmd
            .args(args)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("LOCALAPPDATA", &home)
            .env("USERPROFILE", &home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    assert!(!invoke(&["service", "install"], "").status.success());
    assert!(
        !invoke(&["join", "--name", "--once", "--server", &address], "")
            .status
            .success()
    );
    let joined = if login {
        invoke(
            &[
                "login",
                "--no-browser",
                "--server",
                &address,
                "--name",
                "demo",
                "--space",
                "Demo",
                "--once",
            ],
            "yes\n",
        )
    } else {
        invoke(
            &["join", "--server", &address, "--once"],
            &format!("{code}\nyes\n"),
        )
    };
    assert!(joined.status.success(), "{joined:?}");
    if login {
        let output = String::from_utf8_lossy(&joined.stdout);
        assert!(output.contains("Test Owner"));
        assert!(output.contains("/settings/members"));
        assert!(!output.contains("配对码"));
    }
    assert!(
        invoke(&["run", "--background", "0000000000000000"], "")
            .status
            .success()
    );
    let result = invoke(&["status", "--json"], "");
    assert!(result.status.success(), "{result:?}");
    let status: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(status["state"], "online");
    assert_eq!(status["lastSeen"], 12345);
    assert_eq!(status["fingerprint"].as_str().unwrap().len(), 16);
    assert!(status["workdir"].as_str().is_some_and(|w| !w.is_empty()));
    assert_eq!(status.as_object().unwrap().len(), 7);
    assert!(!status.to_string().contains("private_"));
    #[cfg(target_os = "linux")]
    {
        let dir = home.join(".config/systemd/user");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("calvino-node.service");
        fs::write(&file, "custom").unwrap();
        assert!(!invoke(&["service", "install"], "").status.success());
        assert!(!invoke(&["service", "uninstall"], "").status.success());
        assert_eq!(fs::read_to_string(&file).unwrap(), "custom");
    }
    let status = invoke(&["status"], "");
    assert!(
        String::from_utf8_lossy(&status.stdout).contains("online"),
        "{status:?}"
    );
    assert!(invoke(&["run"], "").status.success());
    mock.join().unwrap();
    assert!(!invoke(&["status"], "").status.success());
    fs::remove_dir_all(home).unwrap();
}
