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
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", server.local_addr().unwrap());
    let home = std::env::temp_dir().join(format!("calvino-flow-{}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let id = format!("private_{}", "a".repeat(36));
    let code = format!("{}.{}", id, "c".repeat(64));
    let mock = thread::spawn(move || {
        server.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(25);
        let mut token = None;
        let mut workdir: Option<String> = None;
        for (op, state) in [
            ("claim", "claimed"),
            ("status", "approved"),
            ("heartbeat", "online"),
            ("status", "online"),
            ("status", "online"),
            ("pollTask", "revoked"),
        ] {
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
            assert_eq!(request["id"], id);
            if op == "claim" {
                workdir = request["workdir"].as_str().map(str::to_owned);
                assert!(workdir.as_deref().is_some_and(|w| !w.is_empty()));
            }
            let hash = format!("{:x}", Sha256::digest(auth.as_bytes()));
            let (status, reply) = if state == "revoked" {
                ("403 Forbidden", json!({"status":403}))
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
        let mut child = Command::new(env!("CARGO_BIN_EXE_calvino"))
            .arg("node")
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
    let joined = invoke(
        &["join", "--server", &address, "--once"],
        &format!("{code}\nyes\n"),
    );
    assert!(joined.status.success(), "{joined:?}");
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
