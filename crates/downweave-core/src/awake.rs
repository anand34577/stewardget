//! Keeps the computer from falling asleep while downloads run. The screen may
//! still turn off. Best effort: where the system offers no way, nothing happens.

/// Held while downloads run; dropping it lets the computer sleep again.
pub(crate) struct Awake(#[allow(dead_code)] imp::Hold);

impl Awake {
    pub fn hold() -> Option<Self> {
        imp::hold().map(Self)
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Power::{
        PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
    };
    use windows_sys::Win32::System::Threading::{
        POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
    };

    pub struct Hold(HANDLE);

    // SAFETY: a power request handle may be used from any thread.
    unsafe impl Send for Hold {}

    pub fn hold() -> Option<Hold> {
        let mut reason: Vec<u16> = "Downloads are running".encode_utf16().chain(Some(0)).collect();
        let context = REASON_CONTEXT {
            Version: 0, // POWER_REQUEST_CONTEXT_VERSION
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 { SimpleReasonString: reason.as_mut_ptr() },
        };
        // SAFETY: `context` and the string it points to outlive the call, which copies them.
        let handle = unsafe { PowerCreateRequest(&context) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let hold = Hold(handle);
        // SAFETY: `handle` is a valid power request.
        (unsafe { PowerSetRequest(handle, PowerRequestSystemRequired) } != 0).then_some(hold)
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            // SAFETY: the handle is valid and closed only here.
            unsafe {
                PowerClearRequest(self.0, PowerRequestSystemRequired);
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(unix)]
mod imp {
    use std::process::{Child, Command, Stdio};

    pub struct Hold(Child);

    pub fn hold() -> Option<Hold> {
        let pid = std::process::id().to_string();
        // Both helpers end by themselves should Downweave crash.
        let mut cmd = if cfg!(target_os = "macos") {
            let mut c = Command::new("caffeinate");
            c.args(["-i", "-w", &pid]);
            c
        } else {
            let mut c = Command::new("systemd-inhibit");
            c.args(["--what=sleep:idle", "--who=Downweave", "--why=Downloads are running", "--mode=block"]);
            c.args(["tail", "--pid", &pid, "-f", "/dev/null"]);
            c
        };
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok().map(Hold)
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(windows)]
    fn can_hold_and_let_go() {
        assert!(super::Awake::hold().is_some());
    }
}
