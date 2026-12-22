//! Starting with Windows.
//!
//! Installed from the MSIX package (Microsoft Store), the package's own
//! startup task is used, which Windows lists under Startup apps.
//!
//! Otherwise:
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

fn task_exists() -> bool {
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

fn plain_is_enabled() -> bool {
    task_exists() || run_key_exists()
}

/// Turns on starting at sign-in. Returns a short note on how it was done.
fn plain_enable() -> String {
    plain_disable();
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

fn plain_disable() {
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

// ---------- public API: picks the packaged or plain way ----------

pub fn is_enabled() -> bool {
    if packaged::is_packaged() { packaged::is_enabled() } else { plain_is_enabled() }
}

/// Turns on starting at sign-in. Returns a short note on how it went.
pub fn enable() -> String {
    if packaged::is_packaged() {
        match packaged::set(true) {
            Ok(()) => "Starts when you sign in".into(),
            Err(e) => e,
        }
    } else {
        plain_enable()
    }
}

pub fn disable() {
    if packaged::is_packaged() {
        if let Err(e) = packaged::set(false) {
            log::warn!("Could not turn off the startup task: {e}");
        }
    } else {
        plain_disable();
    }
}

/// True when this copy was started at sign-in: by the `--background` flag,
/// or by the MSIX package's startup task (which can't pass arguments).
pub fn launched_at_sign_in(background_flag: bool) -> bool {
    background_flag || (packaged::is_packaged() && packaged::launched_by_startup_task())
}

pub fn is_packaged() -> bool {
    packaged::is_packaged()
}

/// The startup task declared in windows/msix/AppxManifest.xml.
mod packaged {
    use windows::core::HSTRING;
    use windows::ApplicationModel::{StartupTask, StartupTaskState};
    use windows::Win32::Foundation::APPMODEL_ERROR_NO_PACKAGE;
    use windows::Win32::Storage::Packaging::Appx::GetCurrentPackageFullName;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    const TASK_ID: &str = "FastMixerStartup";

    /// True when running from an installed MSIX package.
    pub fn is_packaged() -> bool {
        let mut len = 0u32;
        unsafe { GetCurrentPackageFullName(&mut len, None) != APPMODEL_ERROR_NO_PACKAGE }
    }

    /// Runs `f` on a short-lived thread of its own, so waiting for the
    /// Windows Runtime never blocks inside a UI thread's apartment.
    fn on_worker<T: Send + 'static>(
        f: impl FnOnce() -> windows::core::Result<T> + Send + 'static,
    ) -> Result<T, String> {
        std::thread::spawn(move || {
            let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let out = f();
            if init.is_ok() {
                unsafe { CoUninitialize() };
            }
            out
        })
        .join()
        .map_err(|_| "the startup task check crashed".to_string())?
        .map_err(|e| e.to_string())
    }

    fn task() -> windows::core::Result<StartupTask> {
        StartupTask::GetAsync(&HSTRING::from(TASK_ID))?.join()
    }

    pub fn launched_by_startup_task() -> bool {
        use windows::ApplicationModel::Activation::ActivationKind;
        use windows::ApplicationModel::AppInstance;
        on_worker(|| AppInstance::GetActivatedEventArgs()?.Kind())
            .is_ok_and(|kind| kind == ActivationKind::StartupTask)
    }

    pub fn is_enabled() -> bool {
        on_worker(|| task()?.State()).is_ok_and(|s| {
            s == StartupTaskState::Enabled || s == StartupTaskState::EnabledByPolicy
        })
    }

    pub fn set(enabled: bool) -> Result<(), String> {
        if !enabled {
            return on_worker(|| task()?.Disable());
        }
        match on_worker(|| task()?.RequestEnableAsync()?.join())? {
            StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy => Ok(()),
            StartupTaskState::DisabledByUser => Err(
                "FastMixer is turned off under Startup apps in Windows Settings; turn it on there".into(),
            ),
            StartupTaskState::DisabledByPolicy => {
                Err("Your organization doesn't allow apps to start when you sign in".into())
            }
            _ => Err("Windows didn't turn on starting at sign-in".into()),
        }
    }
}
