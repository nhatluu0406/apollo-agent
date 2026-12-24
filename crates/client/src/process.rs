//! Windows process open-then-wait helpers for authenticated runner shutdown.

use std::time::Duration;

use apollo_core::wire::{Discovery, ServiceState, ShutdownAckEnvelope};
use uuid::Uuid;

use crate::connect::{ApiClient, ShutdownTransportPin};
use crate::error::ClientError;

fn shutdown_attachment_from_pin(pin: &ShutdownTransportPin) -> ShutdownAttachment {
    ShutdownAttachment {
        profile_id: pin.profile_id,
        instance_id: pin.instance_id,
        pid: pin.pid,
    }
}

/// Discovery snapshot pinned when the process handle opens (before POST).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShutdownAttachment {
    pub profile_id: Uuid,
    pub instance_id: Uuid,
    pub pid: u32,
}

impl ShutdownAttachment {
    pub fn from_discovery(discovery: &Discovery) -> Self {
        Self {
            profile_id: discovery.profile_id,
            instance_id: discovery.instance_id,
            pid: discovery.pid,
        }
    }
}

/// Bounded CLI `--timeout-secs` conversion (`0` means an immediate wait poll).
pub fn shutdown_wait_duration(timeout_secs: u64) -> Duration {
    const MAX_SECS: u64 = 86_400;
    Duration::from_secs(timeout_secs.min(MAX_SECS))
}

/// Confirms the ack matches the handle opened for the same authenticated attachment.
pub fn verify_shutdown_ack(
    attachment: &ShutdownAttachment,
    ack: &ShutdownAckEnvelope,
) -> Result<(), ClientError> {
    if ack.data.profile_id != attachment.profile_id {
        return Err(ClientError::api_with_details(
            "instance_mismatch",
            "shutdown ack profile_id did not match discovery",
            serde_json::json!({
                "profile_id": ack.data.profile_id,
                "instance_id": ack.data.instance_id,
                "pid": ack.data.pid,
            }),
        ));
    }
    if ack.data.instance_id != attachment.instance_id || ack.data.pid != attachment.pid {
        return Err(ClientError::api_with_details(
            "instance_mismatch",
            "shutdown ack did not match discovery instance/pid",
            serde_json::json!({
                "instance_id": ack.data.instance_id,
                "pid": ack.data.pid,
            }),
        ));
    }
    if ack.data.state != ServiceState::Draining {
        return Err(ClientError::api_with_details(
            "invalid_request",
            "shutdown ack state was not draining",
            serde_json::json!({
                "state": "draining",
            }),
        ));
    }
    Ok(())
}

#[cfg(windows)]
mod win {
    use std::time::Duration;

    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows::Win32::System::Threading::PROCESS_SYNCHRONIZE;
    use windows::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    use crate::error::ClientError;

    pub struct ProcessHandle(HANDLE);

    // SAFETY: a process handle names a kernel object. Any thread may wait on it or close it, and
    // this type only waits, queries the exit code and closes once on drop.
    unsafe impl Send for ProcessHandle {}
    unsafe impl Sync for ProcessHandle {}

    impl Drop for ProcessHandle {
        fn drop(&mut self) {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    /// Opens `pid` with `SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION` before shutdown POST.
    pub fn open_process_for_shutdown(pid: u32) -> Result<ProcessHandle, ClientError> {
        let access = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        let handle = unsafe { OpenProcess(access, false, pid) }.map_err(|err| {
            ClientError::api(
                "transport_interrupted",
                format!("open process {pid} for shutdown wait: {err}"),
            )
        })?;
        if handle.is_invalid() {
            let code = unsafe { GetLastError() };
            return Err(ClientError::api(
                "transport_interrupted",
                format!("open process {pid} returned invalid handle ({code:?})"),
            ));
        }
        Ok(ProcessHandle(handle))
    }

    pub enum WaitOutcome {
        Exited { code: u32 },
        TimedOut,
    }

    /// Whether `pid` names no running process: no process has that ID, or its handle is already
    /// signalled. Any other answer, such as access denied or an ID reused by another program,
    /// counts as running, so the caller falls back to connecting.
    pub fn process_gone(pid: u32) -> bool {
        use windows::Win32::Foundation::ERROR_INVALID_PARAMETER;
        match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
            Ok(handle) if !handle.is_invalid() => {
                let handle = ProcessHandle(handle);
                let waited = unsafe { WaitForSingleObject(handle.0, 0) };
                waited == WAIT_OBJECT_0
            }
            Ok(_) => false,
            Err(err) => err.code() == ERROR_INVALID_PARAMETER.to_hresult(),
        }
    }

    pub fn wait_process_exit(
        handle: &ProcessHandle,
        timeout: Duration,
    ) -> Result<WaitOutcome, ClientError> {
        let millis = timeout.as_millis();
        let wait_ms = if millis >= u32::MAX as u128 {
            u32::MAX
        } else {
            millis as u32
        };
        let waited = unsafe { WaitForSingleObject(handle.0, wait_ms) };
        if waited == WAIT_OBJECT_0 {
            let mut code = 0u32;
            unsafe { GetExitCodeProcess(handle.0, &mut code) }.map_err(|err| {
                ClientError::api(
                    "transport_interrupted",
                    format!("GetExitCodeProcess failed: {err}"),
                )
            })?;
            Ok(WaitOutcome::Exited { code })
        } else if waited == WAIT_TIMEOUT {
            Ok(WaitOutcome::TimedOut)
        } else {
            let err = unsafe { GetLastError() };
            Err(ClientError::api(
                "transport_interrupted",
                format!("WaitForSingleObject failed ({err:?})"),
            ))
        }
    }
}

#[cfg(windows)]
pub use win::{
    open_process_for_shutdown, process_gone, wait_process_exit, ProcessHandle, WaitOutcome,
};

/// Off Windows nothing is known about the process, so callers connect as before.
#[cfg(not(windows))]
pub fn process_gone(_pid: u32) -> bool {
    false
}

#[cfg(not(windows))]
pub struct ProcessHandle;

#[cfg(not(windows))]
pub enum WaitOutcome {
    Exited { code: u32 },
    TimedOut,
}

#[cfg(not(windows))]
pub fn open_process_for_shutdown(_pid: u32) -> Result<ProcessHandle, ClientError> {
    Err(ClientError::api(
        "capability_unavailable",
        "qualified runner process wait is unavailable on this platform",
    ))
}

#[cfg(not(windows))]
pub fn wait_process_exit(
    _handle: &ProcessHandle,
    _timeout: Duration,
) -> Result<WaitOutcome, ClientError> {
    Err(ClientError::api(
        "capability_unavailable",
        "qualified runner process wait is unavailable on this platform",
    ))
}

/// Opens the discovery PID handle, POSTs shutdown, then waits for process exit.
pub async fn shutdown_runner_with_wait(
    client: &ApiClient,
    timeout: Duration,
) -> Result<ShutdownAckEnvelope, ClientError> {
    let pin = client.pin_shutdown_transport();
    let attachment = shutdown_attachment_from_pin(&pin);
    let handle = open_process_for_shutdown(attachment.pid)?;
    client.ensure_shutdown_identity_unchanged(&pin)?;
    let ack = client.shutdown_on_pinned_transport(&pin).await?;
    verify_shutdown_ack(&attachment, &ack)?;
    match wait_process_exit(&handle, timeout)? {
        WaitOutcome::Exited { code: 0 } => Ok(ack),
        WaitOutcome::Exited { code } => Err(ClientError::api_with_details(
            "shutdown_failed",
            format!("runner exited with status {code}"),
            serde_json::json!({
                "instance_id": ack.data.instance_id,
                "pid": ack.data.pid,
                "exit_status": code,
            }),
        )),
        WaitOutcome::TimedOut => Err(ClientError::api_with_details(
            "shutdown_unconfirmed",
            "runner did not exit within timeout",
            serde_json::json!({
                "instance_id": ack.data.instance_id,
                "pid": ack.data.pid,
            }),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use apollo_core::wire::ShutdownAck;
    use uuid::Uuid;

    #[test]
    fn shutdown_wait_duration_zero_is_immediate() {
        assert_eq!(shutdown_wait_duration(0), Duration::from_secs(0));
        assert_eq!(shutdown_wait_duration(30), Duration::from_secs(30));
        assert_eq!(
            shutdown_wait_duration(u64::MAX),
            Duration::from_secs(86_400)
        );
    }

    #[test]
    fn verify_shutdown_ack_rejects_mismatched_instance() {
        let attachment = ShutdownAttachment {
            profile_id: Uuid::new_v4(),
            instance_id: Uuid::new_v4(),
            pid: 4242,
        };
        let ack = ShutdownAckEnvelope {
            data: ShutdownAck {
                profile_id: attachment.profile_id,
                instance_id: Uuid::new_v4(),
                pid: attachment.pid,
                state: ServiceState::Draining,
                already_draining: false,
                extra: Default::default(),
            },
        };
        let err = verify_shutdown_ack(&attachment, &ack).unwrap_err();
        assert_eq!(err.code(), "instance_mismatch");
    }

    #[test]
    fn verify_shutdown_ack_requires_draining_state() {
        let attachment = ShutdownAttachment {
            profile_id: Uuid::new_v4(),
            instance_id: Uuid::new_v4(),
            pid: 4242,
        };
        let ack = ShutdownAckEnvelope {
            data: ShutdownAck {
                profile_id: attachment.profile_id,
                instance_id: attachment.instance_id,
                pid: attachment.pid,
                state: ServiceState::Ready,
                already_draining: false,
                extra: Default::default(),
            },
        };
        let err = verify_shutdown_ack(&attachment, &ack).unwrap_err();
        assert_eq!(err.code(), "invalid_request");
    }
}

#[cfg(all(test, windows))]
mod liveness_tests {
    use super::process_gone;

    #[test]
    fn a_running_process_is_not_gone_and_an_exited_one_is() {
        assert!(!process_gone(std::process::id()));
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "exit 0"])
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        drop(child);
        assert!(process_gone(pid), "pid {pid} has exited");
        assert!(process_gone(0), "no process is opened for id 0");
    }
}
