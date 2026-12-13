//! Isolated unsafe Win32 / WebView2 COM host for YouTube Music.
//!
//! All `unsafe` COM and Win32 calls for WebView2 live strictly in this module;
//! every public item exposes a safe API to `crate::ytmusic`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, GetAvailableCoreWebView2BrowserVersionString, ICoreWebView2, ICoreWebView2Controller,
    ICoreWebView2Environment, ICoreWebView2_19, ICoreWebView2_2, ICoreWebView2_3, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE,
};
use webview2_com::{
    take_pwstr, AddScriptToExecuteOnDocumentCreatedCompletedHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler, ExecuteScriptCompletedHandler,
    NavigationCompletedEventHandler, TrySuspendCompletedHandler, WebMessageReceivedEventHandler, WebResourceRequestedEventHandler,
};
use windows::core::{w, Interface, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW, PostMessageW, PostQuitMessage,
    RegisterClassW, SetForegroundWindow, ShowWindow, TranslateMessage, CW_USEDEFAULT, MSG, SW_HIDE, SW_SHOW, WINDOW_EX_STYLE, WM_APP,
    WM_CLOSE, WM_DESTROY, WM_SIZE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};

const WM_APP_CMD: u32 = WM_APP + 1;
const BRIDGE_JS: &str = include_str!("bridge.js");

/// Returns the installed Edge WebView2 Runtime version string, or `None` if absent.
pub fn runtime_version() -> Option<String> {
    let mut ver = PWSTR::null();
    let hr = unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut ver) };
    if hr.is_ok() && !ver.is_null() {
        Some(take_pwstr(ver))
    } else {
        None
    }
}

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

enum HostCmd {
    Show,
    Hide,
    SetWebViewVisible(bool),
    SuspendLowMemory,
    ResumeFromSuspend,
    ClearCookies,
    Dispatch { payload: Value },
    Shutdown,
}

struct PendingMap {
    map: Mutex<HashMap<String, Sender<Result<Value>>>>,
}

impl PendingMap {
    fn new() -> Self {
        Self { map: Mutex::new(HashMap::new()) }
    }

    fn insert(&self, req_id: String, tx: Sender<Result<Value>>) {
        if let Ok(mut guard) = self.map.lock() {
            guard.insert(req_id, tx);
        }
    }

    fn resolve(&self, req_id: &str, res: Result<Value>) {
        if let Ok(mut guard) = self.map.lock() {
            if let Some(tx) = guard.remove(req_id) {
                let _ = tx.send(res);
            }
        }
    }

    fn fail_all(&self, msg: &str) {
        if let Ok(mut guard) = self.map.lock() {
            for (_, tx) in guard.drain() {
                let _ = tx.send(Err(anyhow!("{msg}")));
            }
        }
    }
}

pub struct HostConfig {
    pub profile_dir: PathBuf,
    pub start_visible: bool,
    pub lean_mode: bool,
}

pub struct WebViewHost {
    cmd_tx: Sender<HostCmd>,
    hwnd: Arc<AtomicIsize>,
    pending: Arc<PendingMap>,
    next_req: AtomicU64,
    thread: Mutex<Option<JoinHandle<()>>>,
}

thread_local! {
    static TLS_STATE: RefCell<Option<StaState>> = const { RefCell::new(None) };
}

struct StaState {
    hwnd: HWND,
    cmd_rx: Receiver<HostCmd>,
    evt_tx: Sender<HostEvent>,
    on_wake: Arc<dyn Fn() + Send + Sync>,
    pending: Arc<PendingMap>,
    block_hidden_assets: Arc<AtomicBool>,
    env: Option<ICoreWebView2Environment>,
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
    buffered_cmds: Vec<HostCmd>,
}

fn drain_and_run_cmds() {
    let batch: Vec<HostCmd> = TLS_STATE.with(|cell| {
        let mut out = Vec::new();
        if let Some(st) = cell.borrow_mut().as_mut() {
            while let Ok(c) = st.cmd_rx.try_recv() {
                out.push(c);
            }
        }
        out
    });
    for cmd in batch {
        run_single_cmd(cmd);
    }
}

fn run_single_cmd(cmd: HostCmd) {
    match cmd {
        HostCmd::Shutdown => {
            let (ctrl, hwnd, pending) = TLS_STATE.with(|cell| {
                let mut b = cell.borrow_mut();
                if let Some(st) = b.as_mut() {
                    let ctrl = st.controller.take();
                    st.webview = None;
                    st.env = None;
                    (ctrl, Some(st.hwnd), Some(st.pending.clone()))
                } else {
                    (None, None, None)
                }
            });
            if let Some(ctrl) = ctrl {
                let _ = unsafe { ctrl.Close() };
            }
            if let Some(p) = pending {
                p.fail_all("webview shutdown");
            }
            if let Some(hwnd) = hwnd {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
        HostCmd::Show => {
            let (ctrl, hwnd, block) = TLS_STATE.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|st| (st.controller.clone(), Some(st.hwnd), Some(st.block_hidden_assets.clone())))
                    .unwrap_or((None, None, None))
            });
            if let Some(b) = block {
                b.store(false, Ordering::Relaxed);
            }
            if let Some(hwnd) = hwnd {
                unsafe {
                    if let Some(ctrl) = &ctrl {
                        let _ = ctrl.SetIsVisible(true);
                        let mut rect = RECT::default();
                        let _ = GetClientRect(hwnd, &mut rect);
                        let _ = ctrl.SetBounds(rect);
                    }
                    let _ = ShowWindow(hwnd, SW_SHOW);
                    let _ = SetForegroundWindow(hwnd);
                }
            }
        }
        HostCmd::Hide => {
            let (ctrl, hwnd, block) = TLS_STATE.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|st| (st.controller.clone(), Some(st.hwnd), Some(st.block_hidden_assets.clone())))
                    .unwrap_or((None, None, None))
            });
            if let Some(b) = block {
                b.store(true, Ordering::Relaxed);
            }
            if let Some(hwnd) = hwnd {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    if let Some(ctrl) = &ctrl {
                        let _ = ctrl.SetBounds(RECT { left: 0, top: 0, right: 160, bottom: 90 });
                    }
                }
            }
        }
        HostCmd::SetWebViewVisible(vis) => {
            let ctrl = TLS_STATE.with(|cell| cell.borrow().as_ref().and_then(|st| st.controller.clone()));
            if let Some(ctrl) = ctrl {
                unsafe {
                    let _ = ctrl.SetIsVisible(vis);
                }
            }
        }
        HostCmd::SuspendLowMemory => {
            let (ctrl, wv) =
                TLS_STATE.with(|cell| cell.borrow().as_ref().map(|st| (st.controller.clone(), st.webview.clone())).unwrap_or((None, None)));
            if let Some(ctrl) = ctrl {
                unsafe {
                    let _ = ctrl.SetIsVisible(false);
                }
            }
            if let Some(wv) = wv {
                if let Ok(wv19) = wv.cast::<ICoreWebView2_19>() {
                    let _ = unsafe { wv19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW) };
                }
                if let Ok(wv3) = wv.cast::<ICoreWebView2_3>() {
                    let handler = TrySuspendCompletedHandler::create(Box::new(|_hr, ok| {
                        log::debug!("ytmusic: WebView2 TrySuspend completed (ok={ok})");
                        Ok(())
                    }));
                    let _ = unsafe { wv3.TrySuspend(&handler) };
                }
            }
        }
        HostCmd::ResumeFromSuspend => {
            let wv = TLS_STATE.with(|cell| cell.borrow().as_ref().and_then(|st| st.webview.clone()));
            if let Some(wv) = wv {
                if let Ok(wv3) = wv.cast::<ICoreWebView2_3>() {
                    let _ = unsafe { wv3.Resume() };
                }
                if let Ok(wv19) = wv.cast::<ICoreWebView2_19>() {
                    let _ = unsafe { wv19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL) };
                }
            }
        }
        HostCmd::ClearCookies => {
            let wv = TLS_STATE.with(|cell| cell.borrow().as_ref().and_then(|st| st.webview.clone()));
            if let Some(wv) = wv {
                if let Ok(wv2) = wv.cast::<ICoreWebView2_2>() {
                    if let Ok(cm) = unsafe { wv2.CookieManager() } {
                        let _ = unsafe { cm.DeleteAllCookies() };
                    }
                }
            }
        }
        HostCmd::Dispatch { payload } => {
            let wv = TLS_STATE.with(|cell| {
                let mut b = cell.borrow_mut();
                if let Some(st) = b.as_mut() {
                    if let Some(wv) = &st.webview {
                        Some(wv.clone())
                    } else {
                        st.buffered_cmds.push(HostCmd::Dispatch { payload: payload.clone() });
                        None
                    }
                } else {
                    None
                }
            });
            if let Some(wv) = wv {
                if let Ok(wv3) = wv.cast::<ICoreWebView2_3>() {
                    let mut is_susp = windows::Win32::Foundation::BOOL(0);
                    if unsafe { wv3.IsSuspended(&mut is_susp) }.is_ok() && is_susp.as_bool() {
                        let _ = unsafe { wv3.Resume() };
                        if let Ok(wv19) = wv.cast::<ICoreWebView2_19>() {
                            let _ = unsafe { wv19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL) };
                        }
                    }
                }
                let script = format!("window.__ABYSS_YTM__ && window.__ABYSS_YTM__.dispatch({});", payload);
                let h = HSTRING::from(script);
                let handler = ExecuteScriptCompletedHandler::create(Box::new(|_hr, _res| Ok(())));
                let _ = unsafe { wv.ExecuteScript(&h, &handler) };
            }
        }
    }
}

fn flush_buffered_cmds() {
    let buffered: Vec<HostCmd> =
        TLS_STATE.with(|cell| cell.borrow_mut().as_mut().map(|st| std::mem::take(&mut st.buffered_cmds)).unwrap_or_default());
    for c in buffered {
        run_single_cmd(c);
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_APP_CMD => {
            drain_and_run_cmds();
            LRESULT(0)
        }
        WM_SIZE => {
            let ctrl = TLS_STATE.with(|cell| cell.borrow().as_ref().and_then(|st| st.controller.clone()));
            if let Some(ctrl) = ctrl {
                let mut rect = RECT::default();
                let _ = GetClientRect(hwnd, &mut rect);
                if rect.right > 0 && rect.bottom > 0 {
                    let _ = ctrl.SetBounds(rect);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            let info = TLS_STATE
                .with(|cell| cell.borrow().as_ref().map(|st| (st.evt_tx.clone(), st.on_wake.clone(), st.block_hidden_assets.clone())));
            if let Some((tx, wake, block)) = info {
                block.store(true, Ordering::Relaxed);
                let _ = tx.send(HostEvent::WindowHiddenByUser);
                wake();
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

impl WebViewHost {
    pub fn spawn(cfg: HostConfig, on_wake: Arc<dyn Fn() + Send + Sync>) -> Result<(Self, Receiver<HostEvent>)> {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (evt_tx, evt_rx) = mpsc::channel();
        let (init_tx, init_rx) = mpsc::channel::<Result<isize>>();
        let hwnd_arc = Arc::new(AtomicIsize::new(0));
        let hwnd_clone = hwnd_arc.clone();
        let pending = Arc::new(PendingMap::new());
        let pending_clone = pending.clone();

        let thread = std::thread::Builder::new()
            .name("abyss-ytm-webview".into())
            .spawn(move || {
                run_sta_thread(cfg, cmd_rx, evt_tx, on_wake, init_tx, hwnd_clone, pending_clone);
            })
            .context("spawn webview STA thread")?;

        let raw_hwnd = init_rx.recv_timeout(Duration::from_secs(15)).context("timed out waiting for WebView2 host window")??;
        hwnd_arc.store(raw_hwnd, Ordering::SeqCst);

        Ok((Self { cmd_tx, hwnd: hwnd_arc, pending, next_req: AtomicU64::new(1), thread: Mutex::new(Some(thread)) }, evt_rx))
    }

    fn post_cmd(&self, cmd: HostCmd) -> Result<()> {
        self.cmd_tx.send(cmd).map_err(|_| anyhow!("webview host channel closed"))?;
        let raw = self.hwnd.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as *mut _), WM_APP_CMD, WPARAM(0), LPARAM(0));
            }
        }
        Ok(())
    }

    pub fn show(&self) -> Result<()> {
        self.post_cmd(HostCmd::Show)
    }

    pub fn hide(&self) -> Result<()> {
        self.post_cmd(HostCmd::Hide)
    }

    pub fn set_webview_visible(&self, vis: bool) -> Result<()> {
        self.post_cmd(HostCmd::SetWebViewVisible(vis))
    }

    pub fn suspend_low_memory(&self) -> Result<()> {
        self.post_cmd(HostCmd::SuspendLowMemory)
    }

    pub fn resume_from_suspend(&self) -> Result<()> {
        self.post_cmd(HostCmd::ResumeFromSuspend)
    }

    pub fn clear_cookies(&self) -> Result<()> {
        self.post_cmd(HostCmd::ClearCookies)
    }

    pub fn fire(&self, mut cmd: Value) -> Result<()> {
        let id = self.next_req.fetch_add(1, Ordering::Relaxed);
        let req_id = format!("f{id}");
        if let Some(obj) = cmd.as_object_mut() {
            obj.insert("v".into(), json!(1));
            obj.insert("reqId".into(), json!(req_id));
        }
        self.post_cmd(HostCmd::Dispatch { payload: cmd })
    }

    pub fn call(&self, mut cmd: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_req.fetch_add(1, Ordering::Relaxed);
        let req_id = format!("r{id}");
        if let Some(obj) = cmd.as_object_mut() {
            obj.insert("v".into(), json!(1));
            obj.insert("reqId".into(), json!(req_id));
        }
        let (tx, rx) = mpsc::channel();
        self.pending.insert(req_id.clone(), tx);
        self.post_cmd(HostCmd::Dispatch { payload: cmd })?;
        match rx.recv_timeout(timeout) {
            Ok(res) => res,
            Err(_) => {
                self.pending.resolve(&req_id, Err(anyhow!("timeout")));
                Err(anyhow!("YT Music bridge call {req_id} timed out"))
            }
        }
    }

    pub fn shutdown(&self) {
        let _ = self.post_cmd(HostCmd::Shutdown);
        if let Some(h) = self.thread.lock().ok().and_then(|mut g| g.take()) {
            let _ = h.join();
        }
    }
}

impl Drop for WebViewHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_sta_thread(
    cfg: HostConfig,
    cmd_rx: Receiver<HostCmd>,
    evt_tx: Sender<HostEvent>,
    on_wake: Arc<dyn Fn() + Send + Sync>,
    init_tx: Sender<Result<isize>>,
    hwnd_arc: Arc<AtomicIsize>,
    pending: Arc<PendingMap>,
) {
    unsafe {
        if let Err(e) = OleInitialize(None) {
            let _ = init_tx.send(Err(anyhow!("OleInitialize failed: {e}")));
            return;
        }
    }

    let hwnd = match create_host_window(cfg.start_visible) {
        Ok(h) => h,
        Err(e) => {
            let _ = init_tx.send(Err(e));
            unsafe { OleUninitialize() };
            return;
        }
    };

    let block_hidden_assets = Arc::new(AtomicBool::new(cfg.lean_mode && !cfg.start_visible));
    hwnd_arc.store(hwnd.0 as isize, Ordering::SeqCst);
    TLS_STATE.with(|cell| {
        *cell.borrow_mut() = Some(StaState {
            hwnd,
            cmd_rx,
            evt_tx: evt_tx.clone(),
            on_wake: on_wake.clone(),
            pending: pending.clone(),
            block_hidden_assets: block_hidden_assets.clone(),
            env: None,
            controller: None,
            webview: None,
            buffered_cmds: Vec::new(),
        });
    });

    if let Err(e) = start_webview2(hwnd, &cfg, evt_tx, on_wake, pending, block_hidden_assets) {
        let _ = init_tx.send(Err(e));
        unsafe {
            let _ = DestroyWindow(hwnd);
            OleUninitialize();
        }
        return;
    }

    let _ = init_tx.send(Ok(hwnd.0 as isize));

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    TLS_STATE.with(|cell| {
        *cell.borrow_mut() = None;
    });
    unsafe {
        OleUninitialize();
    }
}

fn create_host_window(start_visible: bool) -> Result<HWND> {
    unsafe {
        let hinstance = GetModuleHandleW(PCWSTR::null()).context("GetModuleHandleW")?;
        let class_name = w!("AbyssYtmHostWindow");
        let wc = WNDCLASSW { lpfnWndProc: Some(wnd_proc), hInstance: hinstance.into(), lpszClassName: class_name, ..Default::default() };
        let _ = RegisterClassW(&wc);

        // Distinct window title so single_instance::focus_other never mistakes it for "Abyss".
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("Abyss — YouTube Music"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1040,
            740,
            HWND::default(),
            None,
            hinstance,
            None,
        )
        .context("CreateWindowExW")?;

        if start_visible {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        Ok(hwnd)
    }
}

fn start_webview2(
    hwnd: HWND,
    cfg: &HostConfig,
    evt_tx: Sender<HostEvent>,
    on_wake: Arc<dyn Fn() + Send + Sync>,
    pending: Arc<PendingMap>,
    block_hidden_assets: Arc<AtomicBool>,
) -> Result<()> {
    let _ = std::fs::create_dir_all(&cfg.profile_dir);
    let mut args = String::from(
        "--autoplay-policy=no-user-gesture-required \
         --disable-background-timer-throttling \
         --disable-backgrounding-occluded-windows \
         --disable-renderer-backgrounding \
         --disable-features=CalculateNativeWinOcclusion,HardwareMediaKeyHandling,MediaSessionService",
    );
    if cfg.lean_mode {
        args.push_str(
            " --disable-extensions --disable-sync --disable-component-update --disable-default-apps \
              --disable-background-networking --disable-breakpad",
        );
    }

    let options = CoreWebView2EnvironmentOptions::default();
    unsafe {
        options.set_additional_browser_arguments(args);
    }
    let options_iface: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2EnvironmentOptions = options.into();
    let udf = HSTRING::from(cfg.profile_dir.to_string_lossy().as_ref());

    let start_vis = cfg.start_visible;
    let lean_mode = cfg.lean_mode;

    let env_handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |hr, env| {
        if let Err(e) = hr {
            let _ = evt_tx.send(HostEvent::InitFailed(format!("WebView2 environment error: {e}")));
            on_wake();
            return Ok(());
        }
        let Some(env) = env else { return Ok(()) };

        let evt_tx2 = evt_tx.clone();
        let wake2 = on_wake.clone();
        let pending2 = pending.clone();
        let env_for_tls = env.clone();
        let block2 = block_hidden_assets.clone();

        let ctrl_handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |hr, ctrl| {
            if let Err(e) = hr {
                let _ = evt_tx2.send(HostEvent::InitFailed(format!("WebView2 controller error: {e}")));
                wake2();
                return Ok(());
            }
            let Some(ctrl) = ctrl else { return Ok(()) };

            let wv = unsafe { ctrl.CoreWebView2() }?;
            unsafe {
                let rect = if start_vis {
                    let mut r = RECT::default();
                    let _ = GetClientRect(hwnd, &mut r);
                    r
                } else {
                    RECT { left: 0, top: 0, right: 160, bottom: 90 }
                };
                let _ = ctrl.SetBounds(rect);
                let _ = ctrl.SetIsVisible(true);
            }

            let mut msg_token = Default::default();
            let evt_tx3 = evt_tx2.clone();
            let wake3 = wake2.clone();
            let pending3 = pending2.clone();
            let msg_handler = WebMessageReceivedEventHandler::create(Box::new(move |_wv, args| {
                let Some(args) = args else { return Ok(()) };
                let mut raw = PWSTR::null();
                if unsafe { args.TryGetWebMessageAsString(&mut raw) }.is_ok() && !raw.is_null() {
                    let s = take_pwstr(raw);
                    handle_web_message(&s, &evt_tx3, &wake3, &pending3);
                }
                Ok(())
            }));
            unsafe {
                let _ = wv.add_WebMessageReceived(&msg_handler, &mut msg_token);
            }

            let mut nav_token = Default::default();
            let nav_handler = NavigationCompletedEventHandler::create(Box::new(move |_wv, _args| Ok(())));
            unsafe {
                let _ = wv.add_NavigationCompleted(&nav_handler, &mut nav_token);
            }

            if lean_mode {
                unsafe {
                    let _ = wv.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE);
                    let _ = wv.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT);
                }
                let env_for_req = env_for_tls.clone();
                let mut req_token = Default::default();
                let req_handler = WebResourceRequestedEventHandler::create(Box::new(move |_wv, args| {
                    if block2.load(Ordering::Relaxed) {
                        if let Some(args) = args {
                            let allow_block = unsafe { args.Request() }
                                .ok()
                                .and_then(|req| {
                                    let mut uri = PWSTR::null();
                                    unsafe { req.Uri(&mut uri) }.ok().filter(|_| !uri.is_null()).map(|_| take_pwstr(uri))
                                })
                                .is_some_and(|uri| super::should_block_hidden_uri(&uri));
                            if allow_block {
                                if let Ok(resp) = unsafe { env_for_req.CreateWebResourceResponse(None, 204, w!("No Content"), w!("")) } {
                                    let _ = unsafe { args.SetResponse(&resp) };
                                }
                            }
                        }
                    }
                    Ok(())
                }));
                unsafe {
                    let _ = wv.add_WebResourceRequested(&req_handler, &mut req_token);
                }
            }

            let script_h = HSTRING::from(BRIDGE_JS);
            let wv_for_nav = wv.clone();
            let script_handler = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |_hr, _id| {
                let url = HSTRING::from("https://music.youtube.com/");
                let _ = unsafe { wv_for_nav.Navigate(&url) };
                Ok(())
            }));
            unsafe {
                let _ = wv.AddScriptToExecuteOnDocumentCreated(&script_h, &script_handler);
            }

            TLS_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.env = Some(env_for_tls);
                    st.controller = Some(ctrl);
                    st.webview = Some(wv);
                }
            });
            flush_buffered_cmds();
            Ok(())
        }));

        unsafe {
            let _ = env.CreateCoreWebView2Controller(hwnd, &ctrl_handler);
        }
        Ok(())
    }));

    unsafe {
        CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &udf, &options_iface, &env_handler)
            .context("CreateCoreWebView2EnvironmentWithOptions")?;
    }
    Ok(())
}

fn handle_web_message(raw: &str, evt_tx: &Sender<HostEvent>, on_wake: &Arc<dyn Fn() + Send + Sync>, pending: &PendingMap) {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    match val.get("kind").and_then(Value::as_str) {
        Some("res") => {
            let req_id = val.get("reqId").and_then(Value::as_str).unwrap_or("");
            if val.get("ok").and_then(Value::as_bool) == Some(true) {
                pending.resolve(req_id, Ok(val.get("data").cloned().unwrap_or(Value::Null)));
            } else {
                let err = val.get("error").cloned().unwrap_or(Value::Null);
                let msg = err.get("message").and_then(Value::as_str).unwrap_or("bridge error");
                let code = err.get("code").and_then(Value::as_str).unwrap_or("ERR");
                pending.resolve(req_id, Err(anyhow!("{code}: {msg}")));
            }
        }
        Some("evt") => {
            let ev = match val.get("event").and_then(Value::as_str) {
                Some("ready") => Some(HostEvent::Ready { auth: val.get("auth").cloned().unwrap_or(Value::Null) }),
                Some("capabilitiesChanged") => {
                    Some(HostEvent::CapabilitiesChanged { auth: val.get("auth").cloned().unwrap_or(Value::Null) })
                }
                Some("authChanged") => Some(HostEvent::AuthChanged { auth: val.get("auth").cloned().unwrap_or(Value::Null) }),
                Some("state") => Some(HostEvent::State(val.get("state").cloned().unwrap_or(Value::Null))),
                Some("trackEnded") => Some(HostEvent::TrackEnded { nonce: val.get("nonce").and_then(Value::as_u64).unwrap_or(0) }),
                Some("unexpectedTrack") => Some(HostEvent::UnexpectedTrack {
                    actual: val.get("actual").and_then(Value::as_str).unwrap_or("").to_string(),
                    expected: val.get("expected").and_then(Value::as_str).unwrap_or("").to_string(),
                }),
                Some("playbackError") => Some(HostEvent::PlaybackError(val)),
                _ => None,
            };
            if let Some(ev) = ev {
                let _ = evt_tx.send(ev);
                on_wake();
            }
        }
        _ => {}
    }
}
