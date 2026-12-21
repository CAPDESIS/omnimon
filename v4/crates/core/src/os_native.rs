//! Low-level Operating System FFI bindings. Handles direct interactions with Windows API, macOS frameworks, and Linux syscalls.

use crate::killer::{is_immutable_blocked_process, KillError};
use std::path::Path;

#[derive(Debug, Clone, Copy)]
pub struct NativeMemorySnapshot {
    pub total_memory_bytes: u64,
    pub free_memory_bytes: u64,
    pub used_memory_bytes: u64,
    pub free_percent: u32,
    pub swap_used_mb: u64,
}

/// `sysctlbyname` into a POD buffer; `None` unless the kernel accepts the
/// call and reports exactly `size_of::<T>()` bytes.
#[cfg(target_os = "macos")]
fn sysctlbyname_pod<T>(name: &str) -> Option<T> {
    use std::ffi::CString;
    use std::os::raw::c_void;

    let c_name = CString::new(name).ok()?;
    let mut value = std::mem::MaybeUninit::<T>::uninit();
    let mut len = std::mem::size_of::<T>();
    // SAFETY: `c_name` is NUL-terminated and outlives the call; `value` is
    // valid for writes of `len` bytes; `newp`/`newlen` are null/0 (read-only).
    let rc = unsafe {
        libc::sysctlbyname(
            c_name.as_ptr(),
            value.as_mut_ptr().cast::<c_void>(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len != std::mem::size_of::<T>() {
        return None;
    }
    // SAFETY: the kernel filled the whole buffer on success (`len` checked).
    Some(unsafe { value.assume_init() })
}

#[cfg(target_os = "macos")]
fn cached_total_memory() -> Option<u64> {
    use std::sync::OnceLock;
    static HW_MEMSIZE: OnceLock<Option<u64>> = OnceLock::new();
    *HW_MEMSIZE.get_or_init(|| sysctlbyname_pod::<u64>("hw.memsize"))
}

#[cfg(target_os = "macos")]
pub fn collect_native_memory_snapshot() -> Option<NativeMemorySnapshot> {
    let total_memory_bytes = cached_total_memory()?;

    // FFI equivalent of `vm_stat` (issue #307): HOST_VM_INFO64 reports the
    // same page counters, without fork+exec on every 3 s watcher tick.
    let mut vm_stats = std::mem::MaybeUninit::<libc::vm_statistics64>::uninit();
    let mut vm_count = libc::HOST_VM_INFO64_COUNT;
    // `mach_host_self()` hands out a new send right per call; cache the one
    // right for the process lifetime instead of leaking one per tick.
    use std::sync::OnceLock;
    static HOST_PORT: OnceLock<libc::mach_port_t> = OnceLock::new();
    // libc marks `mach_host_self` deprecated in favour of the `mach2`
    // crate; the underlying Mach call is stable ABI, and adding a crate
    // for this one symbol is not warranted.
    #[allow(deprecated)]
    let host_port = *HOST_PORT.get_or_init(|| {
        // SAFETY: mach_host_self always returns a valid host send right.
        unsafe { libc::mach_host_self() }
    });
    // SAFETY: `vm_stats` is valid for writes of HOST_VM_INFO64_COUNT
    // integers; `vm_count` is a valid mutable out-param for the count.
    let rc = unsafe {
        libc::host_statistics64(
            host_port,
            libc::HOST_VM_INFO64,
            vm_stats.as_mut_ptr().cast::<libc::integer_t>(),
            &mut vm_count,
        )
    };
    if rc != 0 {
        return None;
    }
    // SAFETY: on success the kernel filled the whole vm_statistics64 struct.
    let vm_stats = unsafe { vm_stats.assume_init() };

    // SAFETY: sysconf only reads the page-size constant; `_SC_PAGESIZE`
    // always answers on macOS, with the historical 4096 fallback.
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let page_size = u64::try_from(page_size).unwrap_or(0).max(4096);

    let free_bytes = u64::from(vm_stats.free_count).saturating_mul(page_size);
    let inactive_bytes = u64::from(vm_stats.inactive_count).saturating_mul(page_size);
    let available_bytes = free_bytes.saturating_add(inactive_bytes);
    let used_memory_bytes = total_memory_bytes.saturating_sub(available_bytes);
    let free_percent = if total_memory_bytes > 0 {
        ((available_bytes as f64 / total_memory_bytes as f64) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u32
    } else {
        0
    };

    // FFI equivalent of `sysctl -n vm.swapusage` (#307); 0 on failure, as
    // before, so a swap-read error never masks the memory reading.
    let swap_used_mb = sysctlbyname_pod::<libc::xsw_usage>("vm.swapusage")
        .map(|usage| usage.xsu_used / (1024 * 1024))
        .unwrap_or(0);

    Some(NativeMemorySnapshot {
        total_memory_bytes,
        free_memory_bytes: available_bytes,
        used_memory_bytes,
        free_percent,
        swap_used_mb,
    })
}

#[cfg(not(target_os = "macos"))]
pub fn collect_native_memory_snapshot() -> Option<NativeMemorySnapshot> {
    None
}

#[cfg(target_os = "windows")]
pub(crate) fn kill_process_force(
    pid: u32,
    process_name: &str,
    exe_path: Option<&Path>,
) -> Result<(), KillError> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

    struct HandleGuard(HANDLE);

    impl HandleGuard {
        fn new(handle: HANDLE) -> Self {
            Self(handle)
        }

        fn raw(&self) -> HANDLE {
            self.0
        }
    }

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was returned by OpenProcess and is owned by this guard.
                // We close it exactly once on drop, preventing handle leaks.
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    if is_immutable_blocked_process(process_name, exe_path) {
        return Err(KillError::Blocked(process_name.to_string()));
    }

    // SAFETY: OpenProcess is an FFI call. Inputs are plain values and do not borrow memory.
    // We immediately wrap the returned HANDLE in HandleGuard for deterministic cleanup.
    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) }
        .map_err(|_| KillError::KillFailed(pid))?;
    let handle = HandleGuard::new(handle);

    // SAFETY: TerminateProcess is called with a valid process HANDLE owned by HandleGuard.
    let terminated = unsafe { TerminateProcess(handle.raw(), 1) }
        .map(|_| true)
        .unwrap_or(false);

    if terminated {
        Ok(())
    } else {
        Err(KillError::KillFailed(pid))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn kill_process_force(
    pid: u32,
    process_name: &str,
    exe_path: Option<&Path>,
) -> Result<(), KillError> {
    if is_immutable_blocked_process(process_name, exe_path) {
        return Err(KillError::Blocked(process_name.to_string()));
    }

    let native_pid = libc::pid_t::try_from(pid).map_err(|_| KillError::KillFailed(pid))?;
    // SAFETY: libc::kill is an FFI call with POD parameters. `native_pid` conversion is checked.
    let rc = unsafe { libc::kill(native_pid, libc::SIGKILL) };
    if rc == 0 {
        Ok(())
    } else {
        Err(KillError::KillFailed(pid))
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
pub(crate) fn kill_process_force(
    pid: u32,
    process_name: &str,
    exe_path: Option<&Path>,
) -> Result<(), KillError> {
    if is_immutable_blocked_process(process_name, exe_path) {
        return Err(KillError::Blocked(process_name.to_string()));
    }
    Err(KillError::KillFailed(pid))
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn kill_process_force_refuses_protected_process_on_trusted_path() {
        // `launchd` is in the immutable protected set on every platform, and
        // `/sbin/launchd` (macOS) / a `/sbin/` path (Linux) is a trusted system
        // path, so the guard must short-circuit with `Blocked` BEFORE issuing
        // any real signal. PID 999_999_999 would never be terminated regardless
        // because the function returns early.
        let result = kill_process_force(999_999_999, "launchd", Some(Path::new("/sbin/launchd")));
        assert!(
            matches!(result, Err(KillError::Blocked(ref name)) if name == "launchd"),
            "expected Blocked(launchd), got {result:?}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn native_memory_snapshot_macos_satisfies_invariants() {
        // #307: the macOS snapshot must come from libc FFI
        // (host_statistics64 + sysctlbyname), never from spawning
        // `vm_stat`/`sysctl` subprocesses on the 3 s watcher tick.
        let snapshot = collect_native_memory_snapshot().expect("FFI snapshot must succeed");
        assert!(snapshot.total_memory_bytes > 0);
        assert!(snapshot.used_memory_bytes <= snapshot.total_memory_bytes);
        assert!(snapshot.free_memory_bytes <= snapshot.total_memory_bytes);
        assert_eq!(
            snapshot.used_memory_bytes + snapshot.free_memory_bytes,
            snapshot.total_memory_bytes
        );
        assert!(snapshot.free_percent <= 100);
    }

    #[test]
    fn kill_process_force_is_case_insensitive_for_protected_names() {
        // Name matching lowercases the input, so an upper-case protected name on
        // a trusted path must still be blocked (never actually killed).
        let result =
            kill_process_force(999_999_998, "LaunchD", Some(Path::new("/usr/sbin/launchd")));
        assert!(
            matches!(result, Err(KillError::Blocked(ref name)) if name == "LaunchD"),
            "expected Blocked(LaunchD), got {result:?}"
        );
    }
}
