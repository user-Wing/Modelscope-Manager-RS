use anyhow::{Result, ensure};
use std::{env, fs, path::PathBuf};

pub fn is_admin() -> bool {
    unsafe { libc::geteuid() == 0 }
}

fn startup_path() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("HOME").expect("HOME is required")).join(".config")
        })
        .join("autostart/modelscope-manager.desktop")
}

fn startup_entry() -> Result<String> {
    let exe = env::current_exe()?;
    let exe = exe.to_string_lossy();
    ensure!(!exe.contains(['\r', '\n']), "无效的启动路径");
    let escaped = exe
        .replace('\\', r"\\\\")
        .replace('"', r#"\\""#)
        .replace('`', r"\\`")
        .replace('$', r"\\$")
        .replace('%', "%%");
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=ModelScope Manager\nExec=\"{escaped}\"\nTerminal=false\n"
    ))
}

pub fn startup_enabled() -> bool {
    fs::read_to_string(startup_path())
        .is_ok_and(|s| startup_entry().is_ok_and(|expected| s == expected))
}

pub fn set_startup(enabled: bool) -> Result<()> {
    let path = startup_path();
    if enabled {
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, startup_entry()?)?;
    } else if startup_enabled() {
        fs::remove_file(path)?;
    }
    Ok(())
}

pub fn usage() -> Option<(u64, u64)> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let kib = status
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?;
    let mut time = std::mem::MaybeUninit::uninit();
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, time.as_mut_ptr()) } != 0 {
        return None;
    }
    let time = unsafe { time.assume_init() };
    let micros = |t: libc::timeval| (t.tv_sec * 1_000_000 + t.tv_usec) as u64;
    Some((kib * 1024, micros(time.ru_utime) + micros(time.ru_stime)))
}

pub fn trim() {
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::malloc_trim(0);
    }
}
