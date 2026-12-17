//! Windows process open-then-wait helpers for authenticated runner shutdown.

use std::time::Duration;

use crate::error::ClientError;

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
pub use win::{open_process_for_shutdown, wait_process_exit, ProcessHandle, WaitOutcome};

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

use apollo_core::wire::ShutdownAckEnvelope;

use crate::connect::ApiClient;

/// Opens the discovery PID handle, POSTs shutdown, then waits for process exit.
pub async fn shutdown_runner_with_wait(
    client: &ApiClient,
    timeout: Duration,
) -> Result<ShutdownAckEnvelope, ClientError> {
    let discovery = client.discovery();
    let handle = open_process_for_shutdown(discovery.pid)?;
    let ack = match client.shutdown().await {
        Ok(ack) => ack,
        Err(err) => return Err(err),
    };
    if ack.data.instance_id != discovery.instance_id || ack.data.pid != discovery.pid {
        return Err(ClientError::api_with_details(
            "instance_mismatch",
            "shutdown ack did not match discovery instance/pid",
            serde_json::json!({
                "instance_id": ack.data.instance_id,
                "pid": ack.data.pid,
            }),
        ));
    }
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
