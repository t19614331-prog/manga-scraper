use std::hint::black_box;
use std::time::Instant;

#[cfg(windows)]
pub fn check_native_debugger() -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        CheckRemoteDebuggerPresent, IsDebuggerPresent,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    unsafe {
        if IsDebuggerPresent() != 0 {
            return true;
        }
        let mut is_remote: i32 = 0;
        let proc = GetCurrentProcess();
        if CheckRemoteDebuggerPresent(proc, &mut is_remote) != 0 && is_remote != 0 {
            return true;
        }
    }
    false
}

#[cfg(not(windows))]
pub fn check_native_debugger() -> bool {
    false
}

pub fn check_timing_anomaly() -> bool {
    let start = Instant::now();
    let mut acc: u64 = 0;
    for i in 0u64..1000 {
        acc = acc.wrapping_add(black_box(i ^ 0x5A));
    }
    black_box(acc);
    start.elapsed().as_millis() > 100
}

pub fn evaluate_environment() -> Result<(), &'static str> {
    if check_native_debugger() {
        return Err("Native debugger detected");
    }
    if check_timing_anomaly() {
        return Err("Execution timing anomaly detected");
    }
    Ok(())
}
