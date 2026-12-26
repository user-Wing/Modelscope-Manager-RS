use crate::{DavConfig, gateway::encode_path, tools::hidden, tree::clean_path};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    thread,
    time::Duration,
};
use windows::{
    Win32::{
        NetworkManagement::WNet::{
            CONNECT_TEMPORARY, NETRESOURCEW, RESOURCETYPE_DISK, WNetAddConnection2W,
            WNetCancelConnection2W, WNetGetConnectionW,
        },
        Storage::FileSystem::GetLogicalDrives,
    },
    core::{HSTRING, PWSTR},
};

/// A drive is scoped to the app. Drop only disconnects the mapping it created.
pub struct Drive {
    letter: char,
    remote: String,
    child: Option<Child>,
}

impl Drive {
    /// The same virtual path can be mounted as /dav/name or /name.
    pub fn virtual_path(&self) -> String {
        virtual_path(&self.remote)
    }
}

fn virtual_path(remote: &str) -> String {
    let (_, path) = remote
        .split_once(r"\DavWWWRoot\")
        .expect("local_target UNC path");
    let path = path.replace('\\', "/");
    if path == "dav" {
        String::new()
    } else {
        path.strip_prefix("dav/").unwrap_or(&path).to_string()
    }
}

impl Drop for Drive {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        } else {
            let local = HSTRING::from(format!("{}:", self.letter));
            let mut dest = vec![0u16; 32768];
            let mut len = dest.len() as u32;
            unsafe {
                if WNetGetConnectionW(&local, Some(PWSTR(dest.as_mut_ptr())), &mut len).is_ok() {
                    let end = dest.iter().position(|c| *c == 0).unwrap_or(dest.len());
                    if String::from_utf16_lossy(&dest[..end]).eq_ignore_ascii_case(&self.remote) {
                        let _ = WNetCancelConnection2W(&local, Default::default(), false);
                    }
                }
            }
        }
    }
}

fn local_target(host: &str, port: u16, path: &str) -> Result<String> {
    ensure!(
        matches!(host, "127.0.0.1" | "localhost"),
        "Mounting requires a loopback-only gateway"
    );
    let path = clean_path(path)?;
    let suffix = if path.is_empty() { "dav" } else { path };
    ensure!(
        !suffix.contains([':', '?', '*', '"', '<', '>', '|']),
        "Invalid mount path"
    );
    Ok(format!(
        r"\\{host}@{port}\DavWWWRoot\{}",
        suffix.replace('/', "\\")
    ))
}

impl DavConfig {
    pub fn mount(&self, app_dir: &Path, letter: char, path: &str, rclone: bool) -> Result<Drive> {
        let cfg = self;
        let remote = local_target(&cfg.host, self.port, path)?;
        let letter = letter.to_ascii_uppercase();
        ensure!(letter.is_ascii_uppercase(), "Invalid drive letter");
        let mask = unsafe { GetLogicalDrives() };
        ensure!(
            mask & (1 << (letter as u8 - b'A')) == 0,
            "Drive {letter}: is already in use"
        );
        if rclone {
            let child = self.start_rclone(app_dir, letter, path)?;
            return Ok(Drive {
                letter,
                remote,
                child: Some(child),
            });
        }
        let mut local_name: Vec<_> = format!("{letter}:\0").encode_utf16().collect();
        let mut remote_name: Vec<_> = remote.encode_utf16().chain([0]).collect();
        let resource = NETRESOURCEW {
            dwType: RESOURCETYPE_DISK,
            lpLocalName: PWSTR(local_name.as_mut_ptr()),
            lpRemoteName: PWSTR(remote_name.as_mut_ptr()),
            ..Default::default()
        };
        unsafe {
            WNetAddConnection2W(
                &resource,
                &HSTRING::from(&cfg.password),
                &HSTRING::from(&cfg.username),
                CONNECT_TEMPORARY,
            )
            .ok()
            .context(
                "WebDAV mount failed. Check the Windows WebClient service and HTTP Basic settings.",
            )?;
        }
        Ok(Drive {
            letter,
            remote,
            child: None,
        })
    }

    fn start_rclone(&self, app_dir: &Path, letter: char, path: &str) -> Result<Child> {
        let binary = app_dir.join("embedded-tools/rclone/rclone.exe");
        let binary = if binary.is_file() {
            binary
        } else {
            env::split_paths(&env::var_os("PATH").unwrap_or_default())
                .filter(|p| p.is_absolute())
                .map(|p| p.join("rclone.exe"))
                .find(|p| p.is_file())
                .context("Install rclone and WinFsp first")?
        };
        let mut mask = hidden(&binary)
            .args(["obscure", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        writeln!(mask.stdin.take().unwrap(), "{}", self.password)?;
        let output = mask.wait_with_output()?;
        ensure!(
            output.status.success(),
            "rclone could not prepare credentials"
        );
        let obscured = String::from_utf8(output.stdout)?;
        let cache = app_dir.join("data/rclone-cache").join(letter.to_string());
        fs::create_dir_all(&cache)?;
        let path = path.trim_matches('/');
        let url = format!(
            "http://{}:{}/{}/",
            self.host,
            self.port,
            encode_path(if path.is_empty() { "dav" } else { path })
        );
        let log = cache.join("mount.log");
        let mut child = hidden(&binary)
            .env("RCLONE_CONFIG_MODELSCOPE_TYPE", "webdav")
            .env("RCLONE_CONFIG_MODELSCOPE_URL", url)
            .env("RCLONE_CONFIG_MODELSCOPE_VENDOR", "other")
            .env("RCLONE_CONFIG_MODELSCOPE_USER", &self.username)
            .env("RCLONE_CONFIG_MODELSCOPE_PASS", obscured.trim())
            .args([
                "mount",
                "modelscope:",
                &format!("{letter}:"),
                "--config",
                "NUL",
                "--vfs-cache-mode",
                "writes",
                "--volname",
                "ModelScope",
                "--cache-dir",
            ])
            .arg(cache)
            .arg("--log-file")
            .arg(&log)
            .spawn()?;
        thread::sleep(Duration::from_millis(550));
        ensure!(
            child.try_wait()?.is_none(),
            "rclone mount failed. Check WinFsp and {}",
            log.display()
        );
        Ok(child)
    }
}

/// Explicit, separate action. Configures machine-wide HTTP Basic for WebClient,
/// increases file limits and restarts the service after the Windows UAC prompt.
/// Never called by the gateway or by a normal mount attempt.
pub fn prepare_webclient() -> Result<()> {
    let script = r#"
$ErrorActionPreference = 'Stop'
$systemDll = Join-Path $env:SystemRoot 'System32\webclnt.dll'
if (-not (Test-Path -LiteralPath $systemDll -PathType Leaf)) { exit 2 }
$reg = 'HKLM:\SYSTEM\CurrentControlSet\Services\WebClient\Parameters'
if (-not (Get-ItemPropertyValue -LiteralPath $reg -Name ServiceDll -ErrorAction SilentlyContinue)) {
    New-ItemProperty -LiteralPath $reg -Name ServiceDll -PropertyType ExpandString -Value '%SystemRoot%\System32\webclnt.dll' -Force
}
New-ItemProperty -LiteralPath $reg -Name BasicAuthLevel -PropertyType DWord -Value 2 -Force
New-ItemProperty -LiteralPath $reg -Name FileSizeLimitInBytes -PropertyType DWord -Value -1 -Force
New-ItemProperty -LiteralPath $reg -Name FileAttributesLimitInBytes -PropertyType DWord -Value 20000000 -Force
Set-Service -Name WebClient -StartupType Manual
Restart-Service -Name WebClient -Force
(Get-Service -Name WebClient).WaitForStatus('Running', [TimeSpan]::FromSeconds(15))
"#;
    let encoded = STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let elevate = format!(
        "$ErrorActionPreference='Stop'; $p=Start-Process -WindowStyle Hidden -FilePath (Join-Path $PSHOME 'powershell.exe') -ArgumentList @('-NoProfile','-NonInteractive','-EncodedCommand','{encoded}') -Verb RunAs -Wait -PassThru; exit $p.ExitCode"
    );
    let exe = PathBuf::from(env::var_os("SystemRoot").context("Windows directory not found")?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let status = hidden(&exe)
        .args(["-NoProfile", "-NonInteractive", "-Command", &elevate])
        .status()?;
    ensure!(
        status.success(),
        "WebClient configuration failed or was cancelled"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mount_loopback_targets() -> Result<()> {
        for (raw, key) in [
            ("/dav/", ""),
            ("/", ""),
            ("dav/a/b", "a/b"),
            ("/a/b", "a/b"),
        ] {
            assert_eq!(virtual_path(&local_target("localhost", 9867, raw)?), key);
        }
        assert_eq!(
            local_target("127.0.0.1", 9867, "/dav/")?,
            r"\\127.0.0.1@9867\DavWWWRoot\dav"
        );
        assert_eq!(
            local_target("localhost", 9870, "/a/b")?,
            r"\\localhost@9870\DavWWWRoot\a\b"
        );
        assert!(local_target("192.168.0.1", 9867, "/dav").is_err());
        assert!(local_target("0.0.0.0", 9867, "/dav").is_err());
        assert!(local_target("localhost", 9867, "../escape").is_err());
        Ok(())
    }
}
