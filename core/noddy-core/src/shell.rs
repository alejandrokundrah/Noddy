// SPDX-License-Identifier: MPL-2.0
//! A terminal on another computer (`docs/protocol/shell.md`): a paired
//! computer asks for a command line here, and what is typed and printed
//! travels on the same encrypted session. It is off for every computer until
//! this one's user turns the `shell` switch on for it.

use std::sync::Arc;

use noddy_protocol::{
    Envelope, ErrorCode,
    messages::{ShellData, ShellExit, ShellSize, shell, types},
};

use crate::{Error, Result, node::Shared, session::Session};

/// The device toggle that lets a paired computer open a terminal on this one.
pub const TOGGLE: &str = "shell";

// ---- The computer that asks ----

pub(crate) async fn start(shared: &Shared, session: &Session, cols: u16, rows: u16) -> Result<()> {
    let size = ShellSize { cols, rows };
    if !size.is_valid() {
        return Err(Error::Unsupported);
    }
    if !shared.store.get_peer(&session.peer)?.is_some_and(|p| p.caps.contains(shell::HOST)) {
        return Err(Error::Unsupported);
    }
    // Output is accepted from this computer from now on, and only from it.
    shared.shell_clients.lock().unwrap_or_else(|e| e.into_inner()).insert(session.peer);
    let result = async {
        let env = Envelope::new(types::SHELL_START, &size)?;
        session.request(env, crate::session::REQUEST_TIMEOUT).await?.expect(types::OK)?;
        Ok(())
    }
    .await;
    if result.is_err() {
        shared.shell_clients.lock().unwrap_or_else(|e| e.into_inner()).remove(&session.peer);
    }
    result
}

pub(crate) async fn input(session: &Session, data: Vec<u8>) -> Result<()> {
    for chunk in data.chunks(shell::MAX_CHUNK) {
        session.send(Envelope::new(types::SHELL_INPUT, &ShellData { data: chunk.to_vec() })?).await?;
    }
    Ok(())
}

pub(crate) async fn resize(session: &Session, cols: u16, rows: u16) -> Result<()> {
    session.send(Envelope::new(types::SHELL_RESIZE, &ShellSize { cols, rows })?).await
}

pub(crate) async fn stop(session: &Session) -> Result<()> {
    session.send(Envelope::empty(types::SHELL_STOP)).await
}

// ---- The computer that hosts ----

pub(crate) async fn output(shared: &Shared, session: &Session, data: Vec<u8>) -> Result<()> {
    if !shared.shell_hosted.lock().unwrap_or_else(|e| e.into_inner()).contains(&session.peer) {
        return Err(Error::Denied);
    }
    for chunk in data.chunks(shell::MAX_CHUNK) {
        session.send(Envelope::new(types::SHELL_OUTPUT, &ShellData { data: chunk.to_vec() })?).await?;
    }
    Ok(())
}

pub(crate) async fn exit(session: &Session, code: Option<i32>) -> Result<()> {
    session.send(Envelope::new(types::SHELL_EXIT, &ShellExit { code })?).await
}

/// Handles `shell.*` on a session. Returns false for other types.
pub(crate) async fn handle(shared: &Arc<Shared>, session: &Arc<Session>, env: &Envelope) -> Result<bool> {
    let peer = session.peer;
    let platform = shared.platform.clone();
    match env.t.as_str() {
        types::SHELL_START => {
            let size: ShellSize = env.body()?;
            let reply = if !size.is_valid() {
                Envelope::error(ErrorCode::BadMessage, "invalid terminal size")
            } else if !shared.we_offer(shell::HOST) {
                Envelope::error(ErrorCode::Unsupported, "this device doesn't open terminals")
            } else if !shared.toggle_on(&peer, TOGGLE) {
                Envelope::error(ErrorCode::Denied, "terminal access is turned off for this computer")
            } else {
                match tokio::task::spawn_blocking(move || platform.shell_start(&peer, size.cols, size.rows))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()))
                {
                    Ok(()) => {
                        shared.shell_hosted.lock().unwrap_or_else(|e| e.into_inner()).insert(peer);
                        Envelope::empty(types::OK)
                    }
                    Err(reason) => {
                        tracing::warn!(reason, "can't open a terminal");
                        Envelope::error(ErrorCode::Internal, "the terminal couldn't be opened")
                    }
                }
            };
            session.send(reply.reply_to(env.id)).await?;
        }
        types::SHELL_INPUT => {
            let data: ShellData = env.body()?;
            if data.is_valid() && hosting(shared, &peer) {
                tokio::task::spawn_blocking(move || platform.shell_input(&peer, &data.data));
            }
        }
        types::SHELL_RESIZE => {
            let size: ShellSize = env.body()?;
            if size.is_valid() && hosting(shared, &peer) {
                tokio::task::spawn_blocking(move || platform.shell_resize(&peer, size.cols, size.rows));
            }
        }
        types::SHELL_STOP => {
            if shared.shell_hosted.lock().unwrap_or_else(|e| e.into_inner()).remove(&peer) {
                tokio::task::spawn_blocking(move || platform.shell_stop(&peer));
            }
        }
        types::SHELL_OUTPUT => {
            let data: ShellData = env.body()?;
            if data.is_valid()
                && shared.shell_clients.lock().unwrap_or_else(|e| e.into_inner()).contains(&peer)
            {
                platform.shell_output(&peer, data.data);
            }
        }
        types::SHELL_EXIT => {
            let ShellExit { code } = env.body()?;
            if shared.shell_clients.lock().unwrap_or_else(|e| e.into_inner()).remove(&peer) {
                platform.shell_exited(&peer, code);
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Whether `peer` has a terminal open here and is still allowed one: turning
/// the switch off ends it at the next keystroke.
fn hosting(shared: &Shared, peer: &noddy_protocol::DeviceId) -> bool {
    let open = shared.shell_hosted.lock().unwrap_or_else(|e| e.into_inner()).contains(peer);
    if open && !shared.toggle_on(peer, TOGGLE) {
        shared.shell_hosted.lock().unwrap_or_else(|e| e.into_inner()).remove(peer);
        let platform = shared.platform.clone();
        let peer = *peer;
        tokio::task::spawn_blocking(move || platform.shell_stop(&peer));
        return false;
    }
    open
}
