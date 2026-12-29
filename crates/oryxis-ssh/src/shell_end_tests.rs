//! Hermetic tests for how a session's end is read: a shell that exited
//! (`SshSession::shell_exited`) against a link that went away. The app
//! dials the second again by itself and never the first, so mixing them
//! up logs a user back in behind their back or leaves a drop unattended.

use std::sync::Arc;
use std::time::Duration;

use crate::sftp_harness::HARNESS_HOST_KEY;
use crate::{HostKeyCheckCallback, HostKeyStatus, SshEngine};
use oryxis_core::models::connection::{AuthMethod, Connection};
use russh::server::{Auth, Msg, Session};
use russh::{Channel, ChannelId};

/// How the server ends the shell it was asked for.
#[derive(Clone, Copy)]
enum End {
    /// Status, EOF, close: the usual order.
    StatusFirst,
    /// EOF, then the status: allowed too (RFC 4254 fixes no order).
    EofFirst,
    /// The connection goes, with no word on the channel.
    Drop,
}

struct EndingShell {
    end: End,
}

impl russh::server::Handler for EndingShell {
    type Error = russh::Error;

    async fn auth_none(&mut self, _user: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        _channel: Channel<Msg>,
        reply: russh::server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        match self.end {
            End::StatusFirst => {
                session.exit_status_request(channel, 0)?;
                session.eof(channel)?;
                session.close(channel)?;
            }
            End::EofFirst => {
                session.eof(channel)?;
                session.exit_status_request(channel, 0)?;
                session.close(channel)?;
            }
            // An error out of the handler tears the connection down.
            End::Drop => return Err(russh::Error::Disconnect),
        }
        Ok(())
    }
}

async fn spawn_server(end: End) -> u16 {
    let mut config = russh::server::Config::default();
    config
        .keys
        .push(russh::keys::PrivateKey::from_openssh(HARNESS_HOST_KEY).expect("parse host key"));
    let config = Arc::new(config);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind loopback");
    let port = listener.local_addr().expect("local_addr").port();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let config = config.clone();
            tokio::spawn(async move {
                if let Ok(running) = russh::server::run_stream(config, socket, EndingShell { end }).await {
                    let _ = running.await;
                }
            });
        }
    });
    port
}

/// Connect, read until the output stream ends, and say how it was read.
async fn shell_exited_after(end: End) -> bool {
    let port = spawn_server(end).await;
    let mut conn = Connection::new("shell-end-test", "127.0.0.1");
    conn.port = port;
    conn.username = Some("root".to_string());
    conn.auth_method = AuthMethod::Auto;
    let accept_all: HostKeyCheckCallback = Arc::new(|_, _, _, _| HostKeyStatus::Known);
    let engine = SshEngine::new()
        .with_host_key_check(accept_all)
        .with_connect_timeout(Duration::from_secs(10))
        .with_auth_timeout(Duration::from_secs(10));
    let (session, mut output) = engine.connect(&conn, None, None, 80, 24).await.expect("connect");
    tokio::time::timeout(Duration::from_secs(10), async { while output.recv().await.is_some() {} })
        .await
        .expect("the output stream never ended");
    assert!(!session.is_alive(), "the stream ended while the session still read as alive");
    session.shell_exited()
}

#[tokio::test]
async fn an_exit_status_is_a_logout() {
    assert!(shell_exited_after(End::StatusFirst).await);
}

#[tokio::test]
async fn a_status_after_the_eof_is_still_a_logout() {
    assert!(shell_exited_after(End::EofFirst).await);
}

#[tokio::test]
async fn a_connection_that_goes_away_is_not_a_logout() {
    assert!(!shell_exited_after(End::Drop).await);
}
