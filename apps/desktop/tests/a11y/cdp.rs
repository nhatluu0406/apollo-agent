//! DevTools protocol calls from the test process, for screenshots, the accessibility tree and
//! media emulation. `apollo-desktop.exe` has no matching control.

use std::sync::mpsc::channel;
use std::time::Duration;

use serde_json::{json, Value};
use tauri::WebviewWindow;
use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
use windows_core::HSTRING;

pub fn call(window: &WebviewWindow, method: &str, params: Value) -> Value {
    let (sent, received) = channel();
    let name = HSTRING::from(method);
    let params = HSTRING::from(params.to_string());
    window
        .with_webview(move |webview| {
            let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                move |status, json| {
                    let _ = sent.send(status.map(|()| json));
                    Ok(())
                },
            ));
            unsafe {
                let core = webview.controller().CoreWebView2().unwrap();
                core.CallDevToolsProtocolMethod(&name, &params, &handler)
                    .unwrap();
            }
        })
        .unwrap();
    let answer = received
        .recv_timeout(Duration::from_secs(20))
        .unwrap_or_else(|err| panic!("{method}: {err}"))
        .unwrap_or_else(|err| panic!("{method}: {err}"));
    serde_json::from_str(&answer).unwrap()
}

/// The rendered page as PNG bytes.
pub fn screenshot(window: &WebviewWindow) -> Vec<u8> {
    let shot = call(window, "Page.captureScreenshot", json!({ "format": "png" }));
    decode(shot["data"].as_str().unwrap())
}

fn decode(text: &str) -> Vec<u8> {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (mut bits, mut count, mut out) = (0u32, 0, Vec::new());
    for byte in text.bytes().filter(|b| *b != b'=') {
        bits = (bits << 6) | TABLE.iter().position(|c| *c == byte).unwrap() as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    out
}
