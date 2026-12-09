//! A `direct-tcpip` channel handed to the caller as a byte stream, with
//! no local listener: what an embedded client (the remote desktop pane)
//! speaks its own protocol over. The stream keeps the SSH connection it
//! rides alive, and closing it closes the channel only.

use super::*;

use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// A `direct-tcpip` channel as an `AsyncRead + AsyncWrite` stream. It
/// holds the connection it was opened on, so the connection lives as long
/// as the stream does (and as long as any other holder of it); dropping
/// the stream closes the channel.
pub struct TunnelStream {
    stream: russh::ChannelStream<client::Msg>,
    _connection: SharedHandle,
}

impl std::fmt::Debug for TunnelStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TunnelStream").finish_non_exhaustive()
    }
}

impl AsyncRead for TunnelStream {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for TunnelStream {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

impl ForwardConn {
    /// Open a `direct-tcpip` channel to `target_host:target_port` on this
    /// connection and hand it back as a stream. The originator is reported
    /// as `127.0.0.1:0`: there is no local socket behind it.
    pub async fn open_tunnel(&self, target_host: &str, target_port: u16) -> Result<TunnelStream, SshError> {
        let channel = self
            .handle
            .channel_open_direct_tcpip(target_host.to_owned(), u32::from(target_port), "127.0.0.1", 0)
            .await?;
        tracing::info!("tunnel to {}:{} open", target_host, target_port);
        Ok(TunnelStream { stream: channel.into_stream(), _connection: Arc::clone(&self.handle) })
    }
}

impl SshEngine {
    /// Dial `connection` (its whole route: jump chain, proxy, the
    /// prompts this engine was built with) and open one `direct-tcpip`
    /// channel to `target_host:target_port` on it. The connection is the
    /// stream's alone: it closes when the stream is dropped.
    pub async fn connect_tunnel(
        self,
        connection: &Connection,
        password: Option<&str>,
        key_material: Option<KeyMaterial<'_>>,
        target_host: &str,
        target_port: u16,
        resolver: Option<&ConnectionResolver>,
    ) -> Result<TunnelStream, SshError> {
        let conn = self.connect_forward_conn(connection, password, key_material, resolver).await?;
        conn.open_tunnel(target_host, target_port).await
    }
}
