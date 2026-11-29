// SPDX-License-Identifier: GPL-3.0-or-later
//! A terminal another paired computer opened on this one
//! (`docs/protocol/shell.md`): a command line running in a Windows
//! pseudoconsole (ConPTY), as the user who runs Noddy. Core has already checked
//! that this computer's user turned the `shell` switch on for that computer.

use std::{
    collections::HashMap,
    ffi::c_void,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use noddy_core::DeviceId;
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Storage::FileSystem::{ReadFile, WriteFile},
        System::{
            Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole},
            Pipes::CreatePipe,
            Threading::{
                CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
                GetExitCodeProcess, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTUPINFOEXW, STARTUPINFOW,
                TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
            },
        },
    },
    core::{HSTRING, PCWSTR, PWSTR},
};

use crate::core_host;

/// What a running terminal holds on to.
struct Terminal {
    id: u64,
    /// Where keys are written (the pseudoconsole's input).
    input: HANDLE,
    pty: HPCON,
    process: HANDLE,
}

// SAFETY: the handles are plain kernel handles, used under the map's lock.
unsafe impl Send for Terminal {}

static TERMINALS: LazyLock<Mutex<HashMap<DeviceId, Terminal>>> = LazyLock::new(Mutex::default);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn text(e: windows::core::Error) -> String {
    e.to_string()
}

/// Opens a terminal of `cols` x `rows` for `peer`, replacing one it had.
pub fn start(peer: DeviceId, cols: u16, rows: u16) -> Result<(), String> {
    stop(&peer);
    let size = COORD { X: cols as i16, Y: rows as i16 };
    // SAFETY: plain Win32 calls; every handle made here is either handed to
    // the terminal, to the reader thread, or closed on the way out.
    let (terminal, output) = unsafe {
        let (mut in_read, mut in_write) = (HANDLE::default(), HANDLE::default());
        let (mut out_read, mut out_write) = (HANDLE::default(), HANDLE::default());
        CreatePipe(&mut in_read, &mut in_write, None, 0).map_err(text)?;
        if let Err(e) = CreatePipe(&mut out_read, &mut out_write, None, 0) {
            let _ = CloseHandle(in_read);
            let _ = CloseHandle(in_write);
            return Err(text(e));
        }
        let pty = CreatePseudoConsole(size, in_read, out_write, 0);
        // The pseudoconsole keeps its own ends.
        let _ = CloseHandle(in_read);
        let _ = CloseHandle(out_write);
        let pty = match pty {
            Ok(pty) => pty,
            Err(e) => {
                let _ = CloseHandle(in_write);
                let _ = CloseHandle(out_read);
                return Err(text(e));
            }
        };
        match spawn(pty) {
            Ok(process) => (
                Terminal { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), input: in_write, pty, process },
                out_read,
            ),
            Err(e) => {
                ClosePseudoConsole(pty);
                let _ = CloseHandle(in_write);
                let _ = CloseHandle(out_read);
                return Err(e);
            }
        }
    };
    let id = terminal.id;
    let process = terminal.process;
    TERMINALS.lock().unwrap_or_else(|e| e.into_inner()).insert(peer, terminal);
    let reader = SendHandle(output);
    let waiter = SendHandle(process);
    let spawned = std::thread::Builder::new().name("noddy-shell".into()).spawn(move || {
        let (output, process) = (reader, waiter);
        read_until_closed(peer, id, output.0, process.0);
    });
    if let Err(e) = spawned {
        stop(&peer);
        return Err(e.to_string());
    }
    Ok(())
}

struct SendHandle(HANDLE);
// SAFETY: a kernel handle, moved to the one thread that uses it.
unsafe impl Send for SendHandle {}

/// Starts PowerShell (or `cmd` without it) attached to `pty`.
///
/// # Safety
/// `pty` must be a live pseudoconsole.
unsafe fn spawn(pty: HPCON) -> Result<HANDLE, String> {
    // SAFETY: Win32 process creation with an attribute list that lives until
    // the call returns; the thread handle is not needed.
    unsafe {
        let mut bytes = 0usize;
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut bytes);
        let mut buffer = vec![0u8; bytes];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(buffer.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(Some(list), 1, None, &mut bytes).map_err(text)?;
        let attribute = UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            Some(pty.0 as *const c_void),
            std::mem::size_of::<HPCON>(),
            None,
            None,
        );
        if let Err(e) = attribute {
            DeleteProcThreadAttributeList(list);
            return Err(text(e));
        }
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: std::mem::size_of::<STARTUPINFOEXW>() as u32,
                ..Default::default()
            },
            lpAttributeList: list,
        };
        let home = dirs::home_dir().map(|h| HSTRING::from(h.to_string_lossy().as_ref()));
        let mut last = String::new();
        for program in ["powershell.exe -NoLogo", "cmd.exe"] {
            let mut command: Vec<u16> = program.encode_utf16().chain(std::iter::once(0)).collect();
            let mut info = PROCESS_INFORMATION::default();
            let created = CreateProcessW(
                PCWSTR::null(),
                Some(PWSTR(command.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT,
                None,
                home.as_ref().map_or(PCWSTR::null(), |h| PCWSTR(h.as_ptr())),
                &startup as *const STARTUPINFOEXW as *const STARTUPINFOW,
                &mut info,
            );
            match created {
                Ok(()) => {
                    let _ = CloseHandle(info.hThread);
                    DeleteProcThreadAttributeList(list);
                    return Ok(info.hProcess);
                }
                Err(e) => last = text(e),
            }
        }
        DeleteProcThreadAttributeList(list);
        Err(last)
    }
}

/// Sends what the terminal prints to `peer`, in order, until it ends; then
/// tells `peer` how it ended.
fn read_until_closed(peer: DeviceId, id: u64, output: HANDLE, process: HANDLE) {
    let mut buffer = vec![0u8; 8 * 1024];
    let host = core_host::host();
    loop {
        let mut read = 0u32;
        // SAFETY: ReadFile into a buffer that outlives the call.
        let ok = unsafe { ReadFile(output, Some(&mut buffer), Some(&mut read), None) };
        if ok.is_err() || read == 0 {
            break;
        }
        let Some(node) = core_host::node() else { break };
        let chunk = buffer[..read as usize].to_vec();
        if host.runtime.block_on(node.shell_output(peer, chunk)).is_err() {
            // The other computer is gone or no longer allowed.
            break;
        }
    }
    // SAFETY: `output` is this thread's own handle.
    unsafe {
        let _ = CloseHandle(output);
    }
    // It ended by itself (or its console closed): tell the other computer,
    // unless `stop` already closed this terminal.
    let ours = {
        let mut terminals = TERMINALS.lock().unwrap_or_else(|e| e.into_inner());
        if terminals.get(&peer).is_some_and(|t| t.id == id) { terminals.remove(&peer) } else { None }
    };
    let Some(terminal) = ours else { return };
    // SAFETY: waiting on, then reading the exit code of, a process handle we own.
    let code = unsafe {
        let _ = WaitForSingleObject(process, 2000);
        let mut code = 0u32;
        GetExitCodeProcess(process, &mut code).ok().map(|()| code as i32)
    };
    close(terminal);
    if let Some(node) = core_host::node() {
        host.runtime.block_on(node.shell_exit(peer, code));
    }
}

fn close(terminal: Terminal) {
    // SAFETY: closing handles the terminal owned; ClosePseudoConsole ends the
    // console's program and its output.
    unsafe {
        ClosePseudoConsole(terminal.pty);
        let _ = TerminateProcess(terminal.process, 1);
        let _ = CloseHandle(terminal.input);
        let _ = CloseHandle(terminal.process);
    }
}

/// Keys typed by `peer`.
pub fn input(peer: &DeviceId, data: &[u8]) {
    let terminals = TERMINALS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(terminal) = terminals.get(peer) else { return };
    let mut written = 0usize;
    while written < data.len() {
        let mut n = 0u32;
        // SAFETY: WriteFile of bytes that outlive the call.
        let ok = unsafe { WriteFile(terminal.input, Some(&data[written..]), Some(&mut n), None) };
        if ok.is_err() || n == 0 {
            break;
        }
        written += n as usize;
    }
}

/// `peer` resized its terminal.
pub fn resize(peer: &DeviceId, cols: u16, rows: u16) {
    let terminals = TERMINALS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(terminal) = terminals.get(peer) {
        // SAFETY: a live pseudoconsole.
        let _ = unsafe { ResizePseudoConsole(terminal.pty, COORD { X: cols as i16, Y: rows as i16 }) };
    }
}

/// Closes `peer`'s terminal, if it has one.
pub fn stop(peer: &DeviceId) {
    let terminal = TERMINALS.lock().unwrap_or_else(|e| e.into_inner()).remove(peer);
    if let Some(terminal) = terminal {
        close(terminal);
    }
}

/// Closes every terminal (the app is exiting).
pub fn stop_all() {
    let all: Vec<Terminal> =
        TERMINALS.lock().unwrap_or_else(|e| e.into_inner()).drain().map(|(_, t)| t).collect();
    for terminal in all {
        close(terminal);
    }
}
