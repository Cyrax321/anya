use std::{
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use parking_lot::Mutex;
use plate::AppConfig;
use serde::{Deserialize, Serialize};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            BM_GETCHECK, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW,
            DispatchMessageW, GetMessageW, GetWindowTextW, HMENU, MSG, PostQuitMessage,
            RegisterClassW, SW_SHOWNORMAL, SendMessageW, SetWindowTextW, ShowWindow,
            TranslateMessage, WM_COMMAND, WM_DESTROY, WNDCLASSW, WS_BORDER, WS_CAPTION,
            WS_CHILD, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
        },
    },
    core::w,
};

use crate::harness::AgentHarness;

const ID_EDIT_QUERY: usize = 101;
const ID_BTN_SUBMIT: usize = 102;
const ID_CHK_TURBO: usize = 103;
const ID_BTN_COUNTER: usize = 104;
const ID_LBL_STATUS: usize = 105;

const BS_AUTOCHECKBOX_U32: u32 = 0x0003;
const ES_AUTOHSCROLL_U32: u32 = 0x0080;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SandboxState {
    #[serde(default)]
    pub hwnd: isize,
    pub query_text: String,
    pub submitted_text: String,
    pub turbo_enabled: bool,
    pub counter: i32,
    pub status_label: String,
}

static SANDBOX_STATE: std::sync::OnceLock<Arc<Mutex<SandboxState>>> =
    std::sync::OnceLock::new();
static SANDBOX_CTRLS: std::sync::OnceLock<Arc<Mutex<(isize, isize, isize)>>> =
    std::sync::OnceLock::new();
static SANDBOX_STATE_FILE: std::sync::OnceLock<Arc<Mutex<Option<PathBuf>>>> =
    std::sync::OnceLock::new();

fn shared_state() -> &'static Arc<Mutex<SandboxState>> {
    SANDBOX_STATE.get_or_init(|| Arc::new(Mutex::new(SandboxState::default())))
}

fn shared_ctrls() -> &'static Arc<Mutex<(isize, isize, isize)>> {
    SANDBOX_CTRLS.get_or_init(|| Arc::new(Mutex::new((0, 0, 0))))
}

fn shared_state_file() -> &'static Arc<Mutex<Option<PathBuf>>> {
    SANDBOX_STATE_FILE.get_or_init(|| Arc::new(Mutex::new(None)))
}

/// Cross-process handle to the native Win32 Sandbox Target window (`anya sandbox-window`).
/// Running out-of-process ensures authentic cross-process Windows UIA testing without COM re-entrancy.
pub struct SandboxHandle {
    pub hwnd: isize,
    child: Child,
    state_file: PathBuf,
}

impl SandboxHandle {
    pub fn spawn() -> Result<Self> {
        let exe = std::env::current_exe()?;
        let state_file = std::env::temp_dir()
            .join(format!("anya-sandbox-{}.json", uuid::Uuid::new_v4()));

        let mut child = Command::new(exe)
            .arg("sandbox-window")
            .arg("--state-file")
            .arg(&state_file)
            .spawn()?;

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut hwnd_found = 0isize;
        while Instant::now() < deadline {
            if let Ok(raw) = std::fs::read_to_string(&state_file) {
                if let Ok(st) = serde_json::from_str::<SandboxState>(&raw) {
                    if st.hwnd != 0 {
                        hwnd_found = st.hwnd;
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(30));
        }

        if hwnd_found == 0 {
            let _ = child.kill();
            let _ = child.wait();
            return Err(anyhow!("sandbox-window did not appear within 5s"));
        }

        Ok(Self {
            hwnd: hwnd_found,
            child,
            state_file,
        })
    }

    pub fn state(&self) -> SandboxState {
        if let Ok(raw) = std::fs::read_to_string(&self.state_file) {
            if let Ok(st) = serde_json::from_str::<SandboxState>(&raw) {
                return st;
            }
        }
        SandboxState::default()
    }

    pub fn close(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.state_file);
    }
}

impl Drop for SandboxHandle {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.state_file);
    }
}

/// Entry point invoked by `anya sandbox-window --state-file <path>`.
pub fn run_sandbox_window_process(state_file: &Path) -> Result<()> {
    *shared_state_file().lock() = Some(state_file.to_path_buf());
    let hwnd = create_sandbox_window()?;
    {
        let mut st = shared_state().lock();
        *st = SandboxState {
            hwnd: hwnd.0 as isize,
            query_text: String::new(),
            submitted_text: String::new(),
            turbo_enabled: false,
            counter: 0,
            status_label: "Status: Ready | Count: 0 | Turbo: OFF".into(),
        };
        persist_sandbox_state(&st);
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

fn persist_sandbox_state(st: &SandboxState) {
    if let Some(ref path) = *shared_state_file().lock() {
        if let Ok(json) = serde_json::to_string(st) {
            let _ = std::fs::write(path, json);
        }
    }
}

unsafe extern "system" fn sandbox_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let ctrl_id = (wparam.0 & 0xFFFF) as usize;
            let (edit_h, chk_h, lbl_h) = *shared_ctrls().lock();
            let edit_hwnd = HWND(edit_h as *mut core::ffi::c_void);
            let chk_hwnd = HWND(chk_h as *mut core::ffi::c_void);
            let lbl_hwnd = HWND(lbl_h as *mut core::ffi::c_void);

            let mut updated = false;
            {
                let mut st = shared_state().lock();
                if ctrl_id == ID_BTN_SUBMIT {
                    let mut buf = [0u16; 256];
                    let len = unsafe { GetWindowTextW(edit_hwnd, &mut buf) } as usize;
                    st.query_text = String::from_utf16_lossy(&buf[..len]);
                    st.submitted_text = st.query_text.clone();
                    updated = true;
                } else if ctrl_id == ID_CHK_TURBO {
                    let checked = unsafe {
                        SendMessageW(chk_hwnd, BM_GETCHECK, WPARAM(0), LPARAM(0))
                    };
                    st.turbo_enabled = checked.0 != 0;
                    updated = true;
                } else if ctrl_id == ID_BTN_COUNTER {
                    st.counter += 1;
                    updated = true;
                }
                if updated {
                    st.status_label = format!(
                        "Status: {} | Count: {} | Turbo: {}",
                        if st.submitted_text.is_empty() {
                            "Ready".to_string()
                        } else {
                            format!("Submitted {}", st.submitted_text)
                        },
                        st.counter,
                        if st.turbo_enabled { "ON" } else { "OFF" }
                    );
                    persist_sandbox_state(&st);
                    let wide: Vec<u16> = st
                        .status_label
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .collect();
                    unsafe {
                        let _ = SetWindowTextW(
                            lbl_hwnd,
                            windows::core::PCWSTR(wide.as_ptr()),
                        );
                    }
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn create_sandbox_window() -> Result<HWND> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class_name = w!("AnyaSandboxWindowClass");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(sandbox_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            Default::default(),
            class_name,
            w!("Anya Sandbox Target"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            180,
            180,
            460,
            260,
            None,
            None,
            hinstance,
            None,
        )?;

        let edit = CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            w!(""),
            WS_CHILD
                | WS_VISIBLE
                | WS_BORDER
                | WS_TABSTOP
                | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                    ES_AUTOHSCROLL_U32,
                ),
            20,
            24,
            280,
            30,
            hwnd,
            HMENU(ID_EDIT_QUERY as *mut core::ffi::c_void),
            hinstance,
            None,
        )?;

        let _submit = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Submit Query"),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            312,
            24,
            116,
            30,
            hwnd,
            HMENU(ID_BTN_SUBMIT as *mut core::ffi::c_void),
            hinstance,
            None,
        )?;

        let chk = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Enable Turbo"),
            WS_CHILD
