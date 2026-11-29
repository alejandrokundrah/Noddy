// SPDX-License-Identifier: GPL-3.0-or-later
//! `noddy ssh <computer>`: a terminal on a paired computer, over Noddy's own link.
//!
//! The local terminal goes into raw mode so keys (arrows, Ctrl+C…) travel to the
//! other side untouched; what comes back is written straight to the screen.

#![allow(unsafe_code)]

use std::{
    io::{Read, Write},
    sync::OnceLock,
    time::Duration,
};

use anyhow::{Context, Result};
use noddy_core::{DeviceId, Node};
use tokio::sync::mpsc;

static ENDED: OnceLock<mpsc::UnboundedSender<Option<i32>>> = OnceLock::new();

/// What the other computer printed.
pub fn print(data: &[u8]) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(data);
    let _ = out.flush();
}

/// The other side's terminal ended.
pub fn ended(code: Option<i32>) {
    if let Some(tx) = ENDED.get() {
        let _ = tx.send(code);
    }
}

pub async fn run(node: &Node, peer: DeviceId) -> Result<()> {
    let (tx, mut ended_rx) = mpsc::unbounded_channel();
    ENDED.set(tx).map_err(|_| anyhow::anyhow!("a terminal is already open"))?;

    let (cols, rows) = size();
    node.shell_start(peer, cols, rows).await.context(
        "couldn't open a terminal (is the \"terminal\" switch on for this device on that computer?)",
    )?;

    let raw = RawMode::enter();
    let (key_tx, mut key_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut buf = [0u8; 1024];
        while let Ok(n) = stdin.read(&mut buf) {
            if n == 0 || key_tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });

    let mut last = (cols, rows);
    let mut tick = tokio::time::interval(Duration::from_millis(400));
    let code = loop {
        tokio::select! {
            code = ended_rx.recv() => break code.flatten(),
            keys = key_rx.recv() => match keys {
                Some(keys) => {
                    if node.shell_input(peer, keys).await.is_err() {
                        break None;
                    }
                }
                None => {
                    node.shell_stop(peer).await;
                    break Some(0);
                }
            },
            _ = tick.tick() => {
                let now = size();
                if now != last {
                    last = now;
                    let _ = node.shell_resize(peer, now.0, now.1).await;
                }
            }
        }
    };
    node.shell_stop(peer).await;
    drop(raw);
    println!();
    if let Some(code) = code.filter(|c| *c != 0) {
        std::process::exit(code);
    }
    Ok(())
}

fn clamp(cols: u16, rows: u16) -> (u16, u16) {
    (cols.clamp(10, 500), rows.clamp(2, 300))
}

#[cfg(unix)]
fn size() -> (u16, u16) {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    // SAFETY: TIOCGWINSZ fills a `winsize`.
    let ok = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0;
    if ok && ws.ws_col > 0 && ws.ws_row > 0 { clamp(ws.ws_col, ws.ws_row) } else { (80, 24) }
}

#[cfg(unix)]
struct RawMode(Option<libc::termios>);

#[cfg(unix)]
impl RawMode {
    fn enter() -> Self {
        // SAFETY: plain termios calls on stdin.
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut t) != 0 {
                return Self(None);
            }
            let saved = t;
            libc::cfmakeraw(&mut t);
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &t);
            Self(Some(saved))
        }
    }
}

#[cfg(unix)]
impl Drop for RawMode {
    fn drop(&mut self) {
        if let Some(saved) = self.0 {
            // SAFETY: restores the settings read in `enter`.
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &saved) };
        }
    }
}

#[cfg(windows)]
mod win {
    use windows::Win32::System::Console::{
        CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT,
        ENABLE_PROCESSED_INPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        GetConsoleMode, GetConsoleScreenBufferInfo, GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
        SetConsoleMode,
    };

    pub fn size() -> (u16, u16) {
        // SAFETY: reads the console window size.
        unsafe {
            let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
            let ok = GetStdHandle(STD_OUTPUT_HANDLE)
                .and_then(|h| GetConsoleScreenBufferInfo(h, &mut info))
                .is_ok();
            if ok {
                let w = (info.srWindow.Right - info.srWindow.Left + 1).max(0) as u16;
                let h = (info.srWindow.Bottom - info.srWindow.Top + 1).max(0) as u16;
                if w > 0 && h > 0 {
                    return super::clamp(w, h);
                }
            }
        }
        (80, 24)
    }

    pub struct RawMode(Option<(CONSOLE_MODE, CONSOLE_MODE)>);

    impl RawMode {
        pub fn enter() -> Self {
            // SAFETY: console mode calls on the standard handles.
            unsafe {
                let (Ok(i), Ok(o)) = (GetStdHandle(STD_INPUT_HANDLE), GetStdHandle(STD_OUTPUT_HANDLE)) else {
                    return Self(None);
                };
                let (mut mi, mut mo) = (CONSOLE_MODE(0), CONSOLE_MODE(0));
                if GetConsoleMode(i, &mut mi).is_err() || GetConsoleMode(o, &mut mo).is_err() {
                    return Self(None);
                }
                let raw_in = (mi & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT))
                    | ENABLE_VIRTUAL_TERMINAL_INPUT;
                let _ = SetConsoleMode(i, raw_in);
                let _ = SetConsoleMode(o, mo | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
                Self(Some((mi, mo)))
            }
        }
    }

    impl Drop for RawMode {
        fn drop(&mut self) {
            if let Some((mi, mo)) = self.0 {
                // SAFETY: restores the modes read in `enter`.
                unsafe {
                    if let Ok(i) = GetStdHandle(STD_INPUT_HANDLE) {
                        let _ = SetConsoleMode(i, mi);
                    }
                    if let Ok(o) = GetStdHandle(STD_OUTPUT_HANDLE) {
                        let _ = SetConsoleMode(o, mo);
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
use win::{RawMode, size};

#[cfg(not(any(unix, windows)))]
fn size() -> (u16, u16) {
    (80, 24)
}

#[cfg(not(any(unix, windows)))]
struct RawMode;

#[cfg(not(any(unix, windows)))]
impl RawMode {
    fn enter() -> Self {
        Self
    }
}
