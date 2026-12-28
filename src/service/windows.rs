use std::{
    io,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::{Console::FreeConsole, Registry::*},
    },
    core::{PCWSTR, w},
};

const KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE: PCWSTR = w!("CalvinoNode");
const CREATE_NO_WINDOW: u32 = 0x08000000;

pub fn detach() {
    // SAFETY: only the background runner detaches from its login console.
    unsafe {
        FreeConsole();
    }
}

fn error(code: u32) -> String {
    format!(
        "无法访问当前用户登录启动项，{}",
        io::Error::from_raw_os_error(code as i32)
    )
}

fn read() -> Result<Option<String>, String> {
    let mut data = [0u16; 261];
    let mut size = size_of_val(&data) as u32;
    // SAFETY: key and value are NUL-terminated, size is the buffer length in bytes.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            KEY,
            VALUE,
            RRF_RT_REG_SZ,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    match code {
        ERROR_FILE_NOT_FOUND => Ok(None),
        ERROR_SUCCESS => {
            let text =
                String::from_utf16(&data[..size as usize / 2]).map_err(|_| "无效登录启动项")?;
            Ok(Some(text.trim_end_matches('\0').to_owned()))
        }
        _ => Err(error(code)),
    }
}

fn command(exe: &str, fingerprint: &str) -> Result<String, String> {
    let exe = exe.strip_prefix(r"\\?\").unwrap_or(exe);
    if exe.starts_with(r"\\") || exe.starts_with(r"UNC\") || exe.contains('"') {
        return Err("请将程序安装在本地磁盘".into());
    }
    let text = format!(r#""{exe}" node run --background {fingerprint}"#);
    if text.encode_utf16().count() >= 260 {
        return Err("登录启动命令过长，请缩短程序路径".into());
    }
    Ok(text)
}

pub fn matches_registration(fingerprint: &str) -> Result<bool, String> {
    let exe = std::env::current_exe().map_err(|_| "无法获取程序路径")?;
    let expected = command(exe.to_str().ok_or("无效程序路径")?, fingerprint)?;
    Ok(read()?.as_ref() == Some(&expected))
}

pub fn registered() -> Result<bool, String> {
    let Some(value) = read()? else {
        return Ok(false);
    };
    if !value.starts_with('"') || !value.contains("\" node run --background ") {
        return Err("已有其他 CalvinoNode 登录项，请先手动检查".into());
    }
    Ok(true)
}

pub fn install(exe: &str, fingerprint: &str) -> Result<(), String> {
    let data: Vec<u16> = command(exe, fingerprint)?
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: data is a NUL-terminated REG_SZ and remains live throughout the call.
    let code = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            KEY,
            VALUE,
            REG_SZ,
            data.as_ptr().cast(),
            size_of_val(data.as_slice()) as u32,
        )
    };
    if code != ERROR_SUCCESS {
        return Err(error(code));
    }
    if let Err(e) = Command::new(exe)
        .args(["node", "run", "--background", fingerprint])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        uninstall()?;
        return Err(format!("无法启动后台进程，{e}"));
    }
    Ok(())
}

pub fn uninstall() -> Result<(), String> {
    // SAFETY: both strings are NUL-terminated constants under the current user.
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, VALUE) } {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        code => Err(error(code)),
    }
}

#[test]
fn quotes_windows_path() {
    assert_eq!(
        command(r"\\?\C:\我的 应用\calvino.exe", "0123456789abcdef").unwrap(),
        r#""C:\我的 应用\calvino.exe" node run --background 0123456789abcdef"#
    );
    assert!(command(&"a".repeat(256), "0123456789abcdef").is_err());
}
