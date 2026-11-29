// SPDX-License-Identifier: MPL-2.0
//! Pairing over the internet with a short code (`docs/protocol/v0.md` §9.6).
//!
//! A pairing link is too long to read out over a call, and it carries the
//! host's LAN addresses, which are no use to a computer in another country.
//! An internet code is 12 digits (`1234-5678-9012`) that stand for the link:
//!
//! - The host derives a key from the code and runs a small, separate iroh
//!   endpoint under that key, with relays and address publishing on, for as
//!   long as it's in pairing mode. That endpoint answers one thing: the
//!   pairing link.
//! - The joiner derives the same key from the typed code, so it knows which
//!   endpoint to dial (iroh finds it through its address lookup), fetches the
//!   link over that end-to-end encrypted connection, and pairs with it as if
//!   it had been pasted.
//!
//! Only someone who has the code can find that endpoint: its ID is a hash of
//! the code, and 10^12 codes can't be tried online in the few minutes one
//! lives. Holding the code is exactly as good as holding the link, which is
//! what the user meant to share.
//!
//! Both computers need **Connect over the internet** (`away_mode`) on, since
//! the pairing that follows, and every connection after it, goes over the
//! internet too.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use iroh::{
    Endpoint, EndpointAddr, PublicKey, RelayMode, SecretKey,
    address_lookup::{DnsAddressLookup, PkarrPublisher, PkarrResolver},
    endpoint::{Connection, VarInt, presets},
    protocol::{AcceptError, ProtocolHandler, Router},
};
use noddy_protocol::{pairing::PairingUri, read_frame, write_frame};

use crate::{
    Error, Result,
    events::{NodeEvent, PairingEvent, PairingFailure},
    node::Shared,
    pairing,
};

/// The ALPN the code endpoint answers on.
pub const ALPN_CODE: &[u8] = b"noddy-pair-code/0";
/// Digits in a code.
pub const CODE_DIGITS: usize = 12;
/// What a code that leads nowhere fails with ([`PairingFailure::Other`]).
pub const CODE_NOT_FOUND: &str = "no computer is waiting with that code";
/// What joining with a code fails with while `away_mode` is off.
pub const INTERNET_OFF: &str = "connect over the internet is off";

/// Domain separation for the key derived from a code.
const KEY_CONTEXT: &str = "noddy 2026-11 pairing code endpoint key v0";
/// How long the joiner keeps looking for the host: its address can take a
/// few seconds to be published after the code is shown.
const LOOKUP_FOR: Duration = Duration::from_secs(30);
const DIAL_TIMEOUT: Duration = Duration::from_secs(15);
const RETRY_AFTER: Duration = Duration::from_secs(3);
const STEP_TIMEOUT: Duration = Duration::from_secs(15);
/// The longest link the joiner accepts.
const MAX_LINK_LEN: usize = 4096;

/// A new random code, as 12 digits.
fn generate() -> String {
    let n = rand::random::<u64>() % 10u64.pow(CODE_DIGITS as u32);
    format!("{n:0width$}", width = CODE_DIGITS)
}

/// A code as people read it: `1234-5678-9012`.
pub fn format_code(digits: &str) -> String {
    digits.as_bytes().chunks(4).map(String::from_utf8_lossy).collect::<Vec<_>>().join("-")
}

/// The 12 digits of a typed code, ignoring spaces and dashes; `None` if it isn't one.
pub fn normalize(typed: &str) -> Option<String> {
    let mut digits = String::with_capacity(CODE_DIGITS);
    for c in typed.chars() {
        match c {
            '0'..='9' => digits.push(c),
            ' ' | '-' | '.' | '\u{a0}' => {}
            _ => return None,
        }
    }
    (digits.len() == CODE_DIGITS).then_some(digits)
}

/// The code endpoint's key.
fn key_for(digits: &str) -> SecretKey {
    SecretKey::from_bytes(&blake3::derive_key(KEY_CONTEXT, digits.as_bytes()))
}

/// An endpoint that can be found, and find others, over the internet.
async fn internet_endpoint(secret: SecretKey, alpns: Vec<Vec<u8>>) -> Result<Endpoint> {
    Endpoint::builder(presets::Minimal)
        .secret_key(secret)
        .alpns(alpns)
        .relay_mode(RelayMode::Default)
        .address_lookup(PkarrPublisher::n0_dns())
        .address_lookup(PkarrResolver::n0_dns())
        .address_lookup(DnsAddressLookup::n0_dns())
        .bind()
        .await
        .map_err(crate::error::net)
}

/// Enters pairing mode and returns its link and an internet code for it,
/// as `1234-5678-9012`. The code works while pairing mode lasts.
pub(crate) async fn start(shared: &Arc<Shared>) -> Result<(PairingUri, String)> {
    let uri = pairing::start_host(shared).await?;
    let digits = generate();
    let endpoint = internet_endpoint(key_for(&digits), vec![ALPN_CODE.to_vec()]).await?;
    let router = Router::builder(endpoint).accept(ALPN_CODE, Answer(Arc::new(uri.to_uri()))).spawn();

    // Answer until pairing mode ends: paired, cancelled, expired, or replaced
    // by a newer link (which comes with a newer code).
    let weak = Arc::downgrade(shared);
    let secret = uri.secret;
    tokio::spawn(async move {
        let deadline = Instant::now() + pairing::PAIRING_TTL;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let Some(shared) = weak.upgrade() else { break };
            if Instant::now() >= deadline
                || shared.cancel.is_cancelled()
                || !pairing::is_hosting(&shared, &secret)
            {
                break;
            }
        }
        if let Err(e) = router.shutdown().await {
            tracing::debug!(error = %e, "pairing code endpoint shutdown");
        }
    });
    tracing::info!("pairing code ready");
    Ok((uri, format_code(&digits)))
}

/// Answers the joiner with the pairing link.
#[derive(Debug, Clone)]
struct Answer(Arc<String>);

impl ProtocolHandler for Answer {
    async fn accept(&self, conn: Connection) -> std::result::Result<(), AcceptError> {
        let answered = async {
            let (mut send, mut recv) = tokio::time::timeout(STEP_TIMEOUT, conn.accept_bi())
                .await
                .map_err(|_| Error::Timeout)?
                .map_err(crate::error::net)?;
            // The joiner opens the stream with an empty frame.
            let _ = tokio::time::timeout(STEP_TIMEOUT, read_frame(&mut recv)).await;
            write_frame(&mut send, self.0.as_bytes()).await?;
            let _ = send.finish();
            // Let the joiner read it before the connection goes away.
            let _ = tokio::time::timeout(STEP_TIMEOUT, conn.closed()).await;
            Ok::<(), Error>(())
        }
        .await;
        answered.map_err(AcceptError::from_err)
    }
}

/// Pairs with the computer showing internet code `typed`.
pub(crate) async fn join(shared: &Arc<Shared>, typed: &str) -> Result<()> {
    let failed = |reason: &str| {
        shared.emit(NodeEvent::Pairing(PairingEvent::Failed(PairingFailure::Other(reason.to_owned()))));
        Error::Protocol(reason.to_owned())
    };
    let Some(digits) = normalize(typed) else {
        return Err(failed(CODE_NOT_FOUND));
    };
    if !shared.away_mode() {
        return Err(failed(INTERNET_OFF));
    }
    let endpoint = internet_endpoint(SecretKey::generate(), Vec::new()).await?;
    let link = fetch_link(&endpoint, key_for(&digits).public()).await;
    endpoint.close().await;
    let Ok(uri) = link.and_then(|l| PairingUri::parse(&l).map_err(Error::from)) else {
        return Err(failed(CODE_NOT_FOUND));
    };
    if uri.id == shared.id {
        return Err(failed("that's this computer's own code"));
    }
    pairing::join_qr(shared, &uri).await
}

/// Finds the code endpoint and asks it for the pairing link, trying again
/// for a while in case its address isn't published yet.
async fn fetch_link(endpoint: &Endpoint, host: PublicKey) -> Result<String> {
    let started = Instant::now();
    loop {
        let dialed =
            tokio::time::timeout(DIAL_TIMEOUT, endpoint.connect(EndpointAddr::new(host), ALPN_CODE)).await;
        match dialed {
            Ok(Ok(conn)) => {
                let link = ask(&conn).await;
                conn.close(VarInt::from_u32(0), b"thanks");
                return link;
            }
            Ok(Err(e)) => tracing::debug!(error = %e, "pairing code lookup"),
            Err(_) => tracing::debug!("pairing code lookup timed out"),
        }
        if started.elapsed() + RETRY_AFTER >= LOOKUP_FOR {
            return Err(Error::Timeout);
        }
        tokio::time::sleep(RETRY_AFTER).await;
    }
}

async fn ask(conn: &Connection) -> Result<String> {
    let (mut send, mut recv) = conn.open_bi().await.map_err(crate::error::net)?;
    write_frame(&mut send, &[]).await?;
    let frame =
        tokio::time::timeout(STEP_TIMEOUT, read_frame(&mut recv)).await.map_err(|_| Error::Timeout)??;
    let frame = frame.ok_or(Error::Offline)?;
    if frame.len() > MAX_LINK_LEN {
        return Err(Error::Protocol("pairing link too long".into()));
    }
    String::from_utf8(frame).map_err(|_| Error::Protocol("pairing link isn't text".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_twelve_digits_read_in_fours() {
        for _ in 0..100 {
            let digits = generate();
            assert_eq!(digits.len(), CODE_DIGITS);
            assert!(digits.bytes().all(|b| b.is_ascii_digit()), "{digits}");
            let shown = format_code(&digits);
            assert_eq!(shown.len(), 14);
            assert_eq!(normalize(&shown).as_deref(), Some(digits.as_str()));
        }
        assert_eq!(format_code("123456789012"), "1234-5678-9012");
    }

    #[test]
    fn typed_codes_are_forgiving_about_spacing_only() {
        assert_eq!(normalize("1234 5678 9012").as_deref(), Some("123456789012"));
        assert_eq!(normalize(" 1234-5678-9012 ").as_deref(), Some("123456789012"));
        assert_eq!(normalize("123456789012").as_deref(), Some("123456789012"));
        assert_eq!(normalize("1234-5678-901"), None, "too short");
        assert_eq!(normalize("1234-5678-90123"), None, "too long");
        assert_eq!(normalize("noddy://pair?v=0"), None, "a link isn't a code");
    }

    #[test]
    fn both_sides_derive_the_same_endpoint_from_a_code() {
        let host = key_for("123456789012").public();
        assert_eq!(host, key_for(&normalize("1234-5678-9012").unwrap()).public());
        assert_ne!(host, key_for("123456789013").public());
    }
}
