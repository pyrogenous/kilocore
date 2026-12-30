//! TCP accept loop and per-connection state machine (Handshaking -> Status | Login).

use crate::login::{self, LoginSettings};
use crate::net::conn::Conn;
use crate::net::frame::FrameReader;
use crate::net::packets::{self, Handshake, NextState};
use crate::status::StatusCache;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

/// Pre-login packets are tiny; anything bigger is garbage or abuse.
const MAX_PRELOGIN_FRAME: usize = 1024;
/// First byte of a pre-1.7 server list ping.
const LEGACY_PING: u8 = 0xFE;

pub struct Shared {
    pub status: StatusCache,
    pub login: LoginSettings,
    /// Handshake and status must finish within this; login has its own timeout.
    pub timeout: Duration,
}

pub async fn run(listener: TcpListener, shared: Arc<Shared>, max_connections: usize) {
    let permits = Arc::new(Semaphore::new(max_connections));
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(c) => c,
            Err(e) => {
                // e.g. EMFILE: back off instead of spinning.
                tracing::warn!("accept failed: {e}");
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let Ok(permit) = permits.clone().try_acquire_owned() else {
            tracing::debug!("{peer}: dropped, connection limit reached");
            continue;
        };
        let shared = shared.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let (conn, protocol) =
                match tokio::time::timeout(shared.timeout, handle(stream, peer, &shared)).await {
                    Ok(Ok(Some(login))) => login,
                    Ok(Ok(None)) => return,
                    Ok(Err(e)) => return tracing::debug!("{peer}: {e}"),
                    Err(_) => return tracing::debug!("{peer}: timed out"),
                };
            let login = login::run(conn, peer, protocol, &shared.login);
            match tokio::time::timeout(shared.login.timeout, login).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => tracing::debug!("{peer}: login: {e}"),
                Err(_) => tracing::debug!("{peer}: login timed out"),
            }
        });
    }
}

fn invalid(e: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

/// Handshake, then status (answered here) or login (returned to the caller, which
/// runs it under the login timeout).
async fn handle(
    stream: TcpStream,
    peer: SocketAddr,
    shared: &Shared,
) -> io::Result<Option<(Conn, i32)>> {
    stream.set_nodelay(true)?;
    let mut stream = BufReader::with_capacity(512, stream);
    let mut frames = FrameReader::new(MAX_PRELOGIN_FRAME);

    let mut first = [0u8; 1];
    if stream.read(&mut first).await? == 0 {
        return Ok(None); // port probe / TCP check
    }
    if first[0] == LEGACY_PING {
        tracing::debug!("{peer}: legacy ping");
        stream
            .get_mut()
            .write_all(shared.status.legacy_response())
            .await?;
        stream.get_mut().shutdown().await?;
        return Ok(None);
    }

    let frame = frames.read_with_first(&mut stream, first[0]).await?;
    let hs = Handshake::decode(frame).map_err(invalid)?;
    tracing::debug!(
        "{peer}: handshake protocol={} addr={}:{} next={:?}",
        hs.protocol_version,
        hs.server_address,
        hs.server_port,
        hs.next_state
    );
    let protocol = hs.protocol_version;

    match hs.next_state {
        NextState::Status => {
            status(&mut stream, &mut frames, protocol, shared).await?;
            Ok(None)
        }
        // Login Start usually arrives with the handshake; Conn keeps the buffered bytes.
        NextState::Login | NextState::Transfer => Ok(Some((Conn::new(stream), protocol))),
    }
}

async fn status(
    stream: &mut BufReader<TcpStream>,
    frames: &mut FrameReader,
    protocol: i32,
    shared: &Shared,
) -> io::Result<()> {
    let mut sent_status = false;
    // Vanilla flow: Status Request, then Ping Request, then the client closes.
    //
    // We do NOT close first after the Pong: the side that closes first keeps the
    // connection in TIME_WAIT (120 s on Windows). Under heavy pinging that piles up
    // tens of thousands of entries in the server's TCP table and roughly halves
    // throughput. Waiting for the client's FIN moves TIME_WAIT to the client. A client
    // that never closes is cut off by the connection timeout. Further pings on the same
    // connection are answered, which allows persistent-connection benchmarks.
    while let Some(frame) = frames.read(stream).await? {
        let (id, mut body) = packets::split_id(frame).map_err(invalid)?;
        match id {
            packets::STATUS_ID if !sent_status => {
                sent_status = true;
                let pkt = shared.status.response_for(protocol);
                stream.get_mut().write_all(&pkt).await?;
            }
            packets::PING_ID => {
                let payload = body.i64().map_err(invalid)?;
                stream.get_mut().write_all(&packets::pong(payload)).await?;
            }
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unexpected packet 0x{other:02x} in status state"),
                ));
            }
        }
    }
    Ok(())
}
