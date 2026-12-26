//! Current-user startup registration and per-process Windows GPU counters.
use anyhow::Result;
use std::{
    os::windows::ffi::OsStrExt,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::{Performance::*, Registry::*},
    },
    core::{PCWSTR, w},
};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: PCWSTR = w!("ModelScopeManagerRS");

fn command() -> std::io::Result<Vec<u16>> {
    let exe = std::env::current_exe()?;
    let quote = b'"' as u16;
    Ok(std::iter::once(quote)
        .chain(exe.as_os_str().encode_wide())
        .chain([quote, 0])
        .collect())
}

pub fn is_admin() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

pub fn trim() {
    unsafe {
        use windows_sys::Win32::System::{
            ProcessStatus::K32EmptyWorkingSet, Threading::GetCurrentProcess,
        };
        K32EmptyWorkingSet(GetCurrentProcess());
    }
}

pub fn startup_enabled() -> bool {
    let Ok(expected) = command() else {
        return false;
    };
    let mut actual = vec![0u16; expected.len()];
    let mut size = size_of_val(actual.as_slice()) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            NAME,
            RRF_RT_REG_SZ,
            null_mut(),
            actual.as_mut_ptr().cast(),
            &mut size,
        )
    };
    status == ERROR_SUCCESS && actual == expected
}

pub fn set_startup(enabled: bool) -> Result<()> {
    let status = if enabled {
        let bytes = command()?;
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                NAME,
                REG_SZ,
                bytes.as_ptr().cast(),
                size_of_val(bytes.as_slice()) as u32,
            )
        }
    } else if startup_enabled() {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME) }
    } else {
        return Ok(());
    };
    if status != ERROR_SUCCESS && (enabled || status != ERROR_FILE_NOT_FOUND) {
        return Err(std::io::Error::from_raw_os_error(status as i32).into());
    }
    Ok(())
}

struct Query {
    handle: PDH_HQUERY,
    dedicated: PDH_HCOUNTER,
    shared: PDH_HCOUNTER,
}

impl Drop for Query {
    fn drop(&mut self) {
        unsafe {
            PdhCloseQuery(self.handle);
        }
    }
}

impl Query {
    fn open() -> Option<Self> {
        let mut handle = null_mut();
        unsafe {
            if PdhOpenQueryW(null(), 0, &mut handle) != 0 {
                return None;
            }
            let mut q = Self {
                handle,
                dedicated: null_mut(),
                shared: null_mut(),
            };
            for (path, slot) in [
                (
                    w!(r"\GPU Process Memory(*)\Dedicated Usage"),
                    &mut q.dedicated,
                ),
                (w!(r"\GPU Process Memory(*)\Shared Usage"), &mut q.shared),
            ] {
                if PdhAddEnglishCounterW(handle, path, 0, slot) != 0 {
                    return None;
                }
            }
            PdhCollectQueryData(handle);
            Some(q)
        }
    }

    fn read(&self) -> Option<(u64, u64)> {
        if unsafe { PdhCollectQueryData(self.handle) } != 0 {
            return None;
        }
        Some((counter_bytes(self.dedicated)?, counter_bytes(self.shared)?))
    }
}

fn matches_pid(name: &str, pid: u32) -> bool {
    let mut words = name.split('_');
    words
        .find(|word| word.eq_ignore_ascii_case("pid"))
        .is_some()
        && words.next().and_then(|n| n.parse::<u32>().ok()) == Some(pid)
}

fn counter_bytes(counter: PDH_HCOUNTER) -> Option<u64> {
    let mut bytes = 0;
    let mut count = 0;
    unsafe {
        if PdhGetFormattedCounterArrayW(counter, PDH_FMT_LARGE, &mut bytes, &mut count, null_mut())
            != PDH_MORE_DATA
            || bytes == 0
        {
            return None;
        }
        // PDH appends UTF-16 instance names to its array of aligned counters.
        let len = (bytes as usize).div_ceil(size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>());
        let mut buffer = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); len];
        if PdhGetFormattedCounterArrayW(
            counter,
            PDH_FMT_LARGE,
            &mut bytes,
            &mut count,
            buffer.as_mut_ptr(),
        ) != 0
        {
            return None;
        }
        let pid = std::process::id();
        let mut total = 0u64;
        for item in buffer.get(..count as usize)? {
            if item.FmtValue.CStatus > 1 || item.szName.is_null() {
                continue;
            }
            let offset = (item.szName as usize).checked_sub(buffer.as_ptr() as usize)?;
            let remaining = size_of_val(buffer.as_slice()).checked_sub(offset)?;
            if offset % 2 != 0 {
                return None;
            }
            let wide = std::slice::from_raw_parts(item.szName, remaining / 2);
            let end = wide.iter().position(|&u| u == 0)?;
            if matches_pid(&String::from_utf16_lossy(&wide[..end]), pid) {
                total = total.saturating_add(item.FmtValue.Anonymous.largeValue.max(0) as u64);
            }
        }
        Some(total)
    }
}

/// Aggregated over all adapters. None means that Windows has no usable counters.
pub fn gpu_bytes() -> Option<(u64, u64)> {
    thread_local! { static QUERY: Option<Query> = Query::open(); }
    QUERY.with(|q| q.as_ref()?.read())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_pid_in_gpu_instances() {
        assert!(matches_pid("pid_42_luid_0x0_phys_0", 42));
        assert!(matches_pid("gpu_PID_42", 42));
        assert!(!matches_pid("pid_421_luid_0x0", 42));
        assert!(!matches_pid("somepid_42", 42));
        assert!(!matches_pid("_Total", 42));
    }

    #[test]
    fn read_only_system_probe() {
        let value = command().unwrap();
        assert_eq!(value[0], b'"' as u16);
        assert!(value.ends_with(&[b'"' as u16, 0]));
        println!(
            "Startup enabled: {}, GPU memory: {:?}",
            startup_enabled(),
            gpu_bytes()
        );
    }
}
