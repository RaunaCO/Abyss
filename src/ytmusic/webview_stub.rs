//! Safe non-Windows stub for the optional WebView2 YouTube Music host.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Result};
use serde_json::Value;

pub fn runtime_version() -> Option<String> {
    None
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum HostEvent {
    Ready { auth: Value },
    CapabilitiesChanged { auth: Value },
    AuthChanged { auth: Value },
    State(Value),
    TrackEnded { nonce: u64 },
    UnexpectedTrack { actual: String, expected: String },
    PlaybackError(Value),
    WindowHiddenByUser,
    InitFailed(String),
}

pub struct HostConfig {
    pub profile_dir: PathBuf,
    pub start_visible: bool,
    pub lean_mode: bool,
}

pub struct WebViewHost;

#[allow(dead_code)]
impl WebViewHost {
    pub fn spawn(_cfg: HostConfig, _on_wake: Arc<dyn Fn() + Send + Sync>) -> Result<(Self, Receiver<HostEvent>)> {
        bail!("WebView2 YouTube Music playback is only supported on Windows")
    }
    pub fn show(&self) -> Result<()> {
        bail!("unsupported platform")
    }
    pub fn hide(&self) -> Result<()> {
        Ok(())
    }
    pub fn set_webview_visible(&self, _vis: bool) -> Result<()> {
        Ok(())
    }
    pub fn suspend_low_memory(&self) -> Result<()> {
        Ok(())
    }
    pub fn resume_from_suspend(&self) -> Result<()> {
        Ok(())
    }
    pub fn clear_cookies(&self) -> Result<()> {
        Ok(())
    }
    pub fn navigate(&self, _url: &str) -> Result<()> {
        Ok(())
    }
    pub fn fire(&self, _cmd: Value) -> Result<()> {
        Ok(())
    }
    pub fn call(&self, _cmd: Value, _timeout: Duration) -> Result<Value> {
        bail!("unsupported platform")
    }
    pub fn shutdown(&self) {}
}
