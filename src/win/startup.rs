//! Starting with Windows.
//!
//! Apps in the registry Run key are started by Explorer after a delay, often
//! several seconds, and late in the sign-in queue. A Task Scheduler task with a
//! logon trigger starts as soon as the user signs in, so that is tried first,
//! with the Run key as the fallback.

use std::os::windows::process::CommandExt;
use std::process::Command;
use windows_sys::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};

const TASK: &str = "FastMixer";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn exe() -> String {
    std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()
}

fn run(cmd: &str, args: &[&str]) -> bool {
    Command::new(cmd)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn task_exists() -> bool {
    run("schtasks", &["/Query", "/TN", TASK])
}

fn run_key_exists() -> bool {
    let (key, name) = (wide(RUN_KEY), wide(TASK));
    let mut size = 0u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        ) == 0
    }
}

pub fn is_enabled() -> bool {
    task_exists() || run_key_exists()
}

/// Turns on starting at sign-in. Returns a short note on how it was done.
pub fn enable() -> String {
    disable();
    if create_task() {
        log::info!("Start with Windows: Task Scheduler logon task");
        return "Starts right at sign-in (Task Scheduler)".into();
    }
    let value = format!("\"{}\" --background", exe());
    let (key, name, data) = (wide(RUN_KEY), wide(TASK), wide(&value));
    let ok = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            REG_SZ,
            data.as_ptr() as *const _,
            (data.len() * 2) as u32,
        ) == 0
    };
    log::info!("Start with Windows: Run key (task could not be made), ok={ok}");
    if ok {
        "Starts at sign-in (Run key; Windows may delay it a few seconds)".into()
    } else {
        "Could not turn on starting with Windows".into()
    }
}

pub fn disable() {
    if task_exists() {
        run("schtasks", &["/Delete", "/TN", TASK, "/F"]);
    }
    let (key, name) = (wide(RUN_KEY), wide(TASK));
    unsafe {
        RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr());
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn create_task() -> bool {
    let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(d), Ok(u)) => format!("{d}\\{u}"),
        (_, Ok(u)) => u,
        _ => return false,
    };
    // Priority 4 = normal; scheduled tasks default to 7 (below normal), which
    // would give the audio threads a worse start.
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Starts FastMixer audio at sign-in.</Description></RegistrationInfo>
  <Triggers>
    <LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
    <AllowStartOnDemand>true</AllowStartOnDemand>
  </Settings>
  <Actions Context="Author">
    <Exec><Command>{exe}</Command><Arguments>--background</Arguments></Exec>
  </Actions>
</Task>"#,
        user = xml_escape(&user),
        exe = xml_escape(&exe()),
    );
    // schtasks wants the XML file in UTF-16 with a byte order mark.
    let path = std::env::temp_dir().join("fastmixer-task.xml");
    let mut bytes = vec![0xFF, 0xFE];
    for u in xml.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    if std::fs::write(&path, bytes).is_err() {
        return false;
    }
    let ok = run("schtasks", &["/Create", "/TN", TASK, "/XML", &path.display().to_string(), "/F"]);
    let _ = std::fs::remove_file(&path);
    ok
}
