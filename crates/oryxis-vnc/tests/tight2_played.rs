//! TightVNC 2.x's file transfer against a server played here, as TightVNC
//! 2.8.91's source serves it (no TightVNC 2 server runs outside Windows):
//! announced through the Tight type's capabilities, then every request and
//! reply as bytes on the wire.

use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oryxis_vnc::{Chunk, FileError, FileProtocol, Password, ReconnectPolicy, Surface, VncConfig};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream};

fn config() -> VncConfig {
    VncConfig {
        server_name: "tight".into(),
        username: String::new(),
        xvp_target: String::new(),
        password: Password::new(""),
        shared: true,
        apple_profile: true,
        clipboard: true,
        reconnect: ReconnectPolicy { attempts: 0, ..ReconnectPolicy::default() },
        encodings: None,
        security: None,
        require_tls: false,
        openh264_library: None,
        quality: Default::default(),
        view_only: false,
        audio: false,
        audio_tap: None,
        tally: None,
    }
}

fn cap(out: &mut Vec<u8>, code: u32, name: &[u8; 8]) {
    out.extend_from_slice(&code.to_be_bytes());
    out.extend_from_slice(b"TGHT");
    out.extend_from_slice(name);
}

const SERVER: [(u32, &[u8; 8]); 11] = [
    (0xFC00_0103, b"FTSFLRLY"),
    (0xFC00_0107, b"FTSFURLY"),
    (0xFC00_0109, b"FTSUDRLY"),
    (0xFC00_010B, b"FTSUERLY"),
    (0xFC00_010D, b"FTSFDRLY"),
    (0xFC00_010F, b"FTSDDRLY"),
    (0xFC00_0110, b"FTSDERLY"),
    (0xFC00_0112, b"FTSMDRLY"),
    (0xFC00_0114, b"FTSFTRLY"),
    (0xFC00_0116, b"FTSFMRLY"),
    (0xFC00_0119, b"FTLRFRLY"),
];
const CLIENT: [(u32, &[u8; 8]); 9] = [
    (0xFC00_0102, b"FTCFLRST"),
    (0xFC00_0106, b"FTCFURST"),
    (0xFC00_0108, b"FTCUDRST"),
    (0xFC00_010A, b"FTCUERST"),
    (0xFC00_010C, b"FTCFDRST"),
    (0xFC00_010E, b"FTCDDRST"),
    (0xFC00_0111, b"FTCMDRST"),
    (0xFC00_0113, b"FTCFRRST"),
    (0xFC00_0115, b"FTCFMRST"),
];

/// The handshake of a TightVNC 2.8 server with no password: Tight chosen,
/// its capabilities announced.
async fn handshake(server: &mut DuplexStream) {
    server.write_all(b"RFB 003.008\n").await.unwrap();
    let mut banner = [0u8; 12];
    server.read_exact(&mut banner).await.unwrap();
    server.write_all(&[2, 1, 16]).await.unwrap();
    assert_eq!(server.read_u8().await.unwrap(), 16, "the Tight type, for its capabilities");
    // No tunnels, no authentication, then the result (RFB 3.8).
    server.write_all(&[0; 8]).await.unwrap();
    server.write_all(&0u32.to_be_bytes()).await.unwrap();
    server.read_u8().await.unwrap();
    let mut init = vec![0, 8, 0, 4, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0];
    init.extend_from_slice(&0u32.to_be_bytes());
    // The interaction capabilities: other TightVNC messages among them.
    init.extend_from_slice(&(SERVER.len() as u16 + 1).to_be_bytes());
    init.extend_from_slice(&(CLIENT.len() as u16 + 1).to_be_bytes());
    init.extend_from_slice(&[0, 0, 0, 0]);
    cap(&mut init, 0xFC00_0201, b"CUTTEXTU");
    for (code, name) in SERVER {
        cap(&mut init, code, name);
    }
    for (code, name) in CLIENT {
        cap(&mut init, code, name);
    }
    cap(&mut init, 0xFC00_0200, b"CUTTEXTU");
    server.write_all(&init).await.unwrap();
}

/// The client's next file transfer request (its id and body), the RFB
/// messages around it passed over.
async fn request(server: &mut DuplexStream) -> (u32, Vec<u8>) {
    tokio::time::timeout(Duration::from_secs(10), next_request(server)).await.expect("the client's next request in time")
}

async fn next_request(server: &mut DuplexStream) -> (u32, Vec<u8>) {
    loop {
        let kind = server.read_u8().await.unwrap();
        match kind {
            0 => skip(server, 19).await,
            2 => {
                server.read_u8().await.unwrap();
                let n = server.read_u16().await.unwrap();
                skip(server, usize::from(n) * 4).await;
            }
            3 => skip(server, 9).await,
            0xFC => {
                let mut rest = [0u8; 3];
                server.read_exact(&mut rest).await.unwrap();
                let id = u32::from_be_bytes([0xFC, rest[0], rest[1], rest[2]]);
                let mut body = Vec::new();
                match id {
                    0xFC00_0102 => {
                        read_fixed(server, &mut body, 1).await;
                        read_string(server, &mut body).await;
                    }
                    0xFC00_0111 | 0xFC00_0113 => read_string(server, &mut body).await,
                    0xFC00_0115 => {
                        read_string(server, &mut body).await;
                        read_string(server, &mut body).await;
                    }
                    0xFC00_010C => {
                        read_string(server, &mut body).await;
                        read_fixed(server, &mut body, 8).await;
                    }
                    0xFC00_010E => read_fixed(server, &mut body, 5).await,
                    0xFC00_0106 => {
                        read_string(server, &mut body).await;
                        read_fixed(server, &mut body, 9).await;
                    }
                    0xFC00_0108 => {
                        read_fixed(server, &mut body, 9).await;
                        let n = u32::from_be_bytes(body[1..5].try_into().unwrap()) as usize;
                        read_fixed(server, &mut body, n).await;
                    }
                    0xFC00_010A => read_fixed(server, &mut body, 10).await,
                    other => panic!("a request this server does not know: {other:#x}"),
                }
                return (id, body);
            }
            other => panic!("client message {other}"),
        }
    }
}

async fn read_string(server: &mut DuplexStream, body: &mut Vec<u8>) {
    let n = server.read_u32().await.unwrap();
    body.extend_from_slice(&n.to_be_bytes());
    read_fixed(server, body, n as usize).await;
}

async fn read_fixed(server: &mut DuplexStream, body: &mut Vec<u8>, n: usize) {
    let mut b = vec![0u8; n];
    server.read_exact(&mut b).await.unwrap();
    body.extend_from_slice(&b);
}

async fn skip(server: &mut DuplexStream, n: usize) {
    let mut b = vec![0u8; n];
    server.read_exact(&mut b).await.unwrap();
}

/// A StringUTF8 as TightVNC writes it (the NUL counted).
fn string(text: &str) -> Vec<u8> {
    let mut out = (text.len() as u32 + 1).to_be_bytes().to_vec();
    out.extend_from_slice(text.as_bytes());
    out.push(0);
    out
}

fn block(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0];
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    out
}

fn list_reply(entries: &[(&str, u64, u64, u16)]) -> Vec<u8> {
    let mut content = (entries.len() as u32).to_be_bytes().to_vec();
    for (name, size, time, flags) in entries {
        content.extend_from_slice(&size.to_be_bytes());
        content.extend_from_slice(&time.to_be_bytes());
        content.extend_from_slice(&flags.to_be_bytes());
        content.extend_from_slice(&string(name));
    }
    let mut out = 0xFC00_0103u32.to_be_bytes().to_vec();
    out.extend_from_slice(&block(&content));
    out
}

fn reply(id: u32) -> Vec<u8> {
    id.to_be_bytes().to_vec()
}

#[tokio::test]
async fn tightvnc_2s_file_transfer_runs_every_request_as_its_server_answers() {
    let (client, mut server) = tokio::io::duplex(1 << 20);
    let client = Arc::new(Mutex::new(Some(client)));
    let surface = Arc::new(Mutex::new(Surface::new(1, 1)));
    let (events_tx, _events) = tokio::sync::mpsc::unbounded_channel();
    let session = oryxis_vnc::start(
        move |_| {
            let stream = client.lock().unwrap().take();
            async move {
                stream
                    .map(|s| (s, SocketAddr::from(([127, 0, 0, 1], 0))))
                    .ok_or_else(|| std::io::Error::other("one connection only"))
            }
        },
        config(),
        Arc::new(|_| false),
        surface,
        events_tx,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    handshake(&mut server).await;
    let files = session.files.clone();
    for _ in 0..200 {
        if files.protocol().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(files.protocol(), Some(FileProtocol::Tight2));

    let client_side = tokio::spawn(async move {
        // The drives, then a folder on one.
        let drives = files.list("/").await.unwrap();
        assert_eq!(drives.entries.len(), 1);
        assert!(drives.entries[0].is_dir && drives.entries[0].name == "C:");
        let folder = files.list("/C:").await.unwrap();
        assert_eq!(folder.path, "/C:");
        let file = &folder.entries[0];
        assert_eq!((file.name.as_str(), file.size, file.is_dir), ("ação.txt", 6, false));
        assert_eq!(file.modified, Some(std::time::UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)));

        // Asked block by block until the end says the time.
        let mut download = files.download("/C:/ação.txt").await.unwrap();
        let mut got = Vec::new();
        let end = loop {
            match download.chunks.recv().await.unwrap().unwrap() {
                Chunk::Data(b) => got.extend_from_slice(&b),
                Chunk::End { modified } => break modified,
            }
        };
        assert_eq!(got, b"abcdef");
        assert_eq!(end, Some(std::time::UNIX_EPOCH + Duration::from_millis(1_600_000_000_000)));

        // One block at a time, each answered.
        let data: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        let when = std::time::UNIX_EPOCH + Duration::from_secs(1_650_000_000);
        let mut upload = files.upload("/C:/up.bin", data.len() as u64, Some(when)).await.unwrap();
        upload.send(data).await.unwrap();
        upload.finish().await.unwrap();

        files.create_dir("/C:/made").await.unwrap();
        files.rename("/C:/made", "/C:/kept").await.unwrap();
        // A folder with something in it is not emptied from here (TightVNC
        // 2 lists a junction as a folder); emptied, it goes.
        assert!(matches!(files.delete_tree("/C:/kept").await, Err(FileError::Refused(_))));
        files.delete("/C:/kept/inner.txt").await.unwrap();
        files.delete_tree("/C:/kept").await.unwrap();
        match files.create_dir("/C:/kept").await {
            Err(FileError::Refused(why)) => assert_eq!(why, "Directory already exists"),
            other => panic!("{other:?}"),
        }
    });

    let expect = |server_saw: (u32, Vec<u8>), id: u32, body: Vec<u8>| {
        assert_eq!(server_saw, (id, body));
    };
    // The drives.
    let mut list_root = vec![0];
    list_root.extend_from_slice(&string("/"));
    expect(request(&mut server).await, 0xFC00_0102, list_root);
    server.write_all(&list_reply(&[("C:", 0, 0, 1)])).await.unwrap();
    let mut list_c = vec![0];
    list_c.extend_from_slice(&string("/C:"));
    expect(request(&mut server).await, 0xFC00_0102, list_c);
    server.write_all(&list_reply(&[("ação.txt", 6, 1_700_000_000_123, 0)])).await.unwrap();

    let mut start = string("/C:/ação.txt");
    start.extend_from_slice(&0u64.to_be_bytes());
    expect(request(&mut server).await, 0xFC00_010C, start);
    server.write_all(&reply(0xFC00_010D)).await.unwrap();
    for part in [&b"abc"[..], &b"def"[..]] {
        let (id, body) = request(&mut server).await;
        assert_eq!(id, 0xFC00_010E);
        assert_eq!(body[0], 0, "no compression asked");
        let mut answer = reply(0xFC00_010F);
        answer.extend_from_slice(&block(part));
        server.write_all(&answer).await.unwrap();
    }
    assert_eq!(request(&mut server).await.0, 0xFC00_010E);
    let mut end = reply(0xFC00_0110);
    end.push(0);
    end.extend_from_slice(&1_600_000_000_000u64.to_be_bytes());
    server.write_all(&end).await.unwrap();

    let mut start = string("/C:/up.bin");
    start.push(1);
    start.extend_from_slice(&0u64.to_be_bytes());
    expect(request(&mut server).await, 0xFC00_0106, start);
    server.write_all(&reply(0xFC00_0107)).await.unwrap();
    let mut received = Vec::new();
    loop {
        let (id, body) = request(&mut server).await;
        if id == 0xFC00_010A {
            let mut end = 0u16.to_be_bytes().to_vec();
            end.extend_from_slice(&1_650_000_000_000u64.to_be_bytes());
            assert_eq!(body, end);
            server.write_all(&reply(0xFC00_010B)).await.unwrap();
            break;
        }
        assert_eq!(id, 0xFC00_0108);
        assert!(body.len() - 9 <= 128 * 1024);
        received.extend_from_slice(&body[9..]);
        server.write_all(&reply(0xFC00_0109)).await.unwrap();
    }
    assert_eq!(received, (0..200_000u32).map(|i| i as u8).collect::<Vec<_>>());

    expect(request(&mut server).await, 0xFC00_0111, string("/C:/made"));
    server.write_all(&reply(0xFC00_0112)).await.unwrap();
    let mut rename = string("/C:/made");
    rename.extend_from_slice(&string("/C:/kept"));
    expect(request(&mut server).await, 0xFC00_0115, rename);
    server.write_all(&reply(0xFC00_0116)).await.unwrap();
    let mut list_kept = vec![0];
    list_kept.extend_from_slice(&string("/C:/kept"));
    expect(request(&mut server).await, 0xFC00_0102, list_kept);
    server.write_all(&list_reply(&[("inner.txt", 1, 0, 0)])).await.unwrap();
    expect(request(&mut server).await, 0xFC00_0113, string("/C:/kept/inner.txt"));
    server.write_all(&reply(0xFC00_0114)).await.unwrap();
    let mut list_kept = vec![0];
    list_kept.extend_from_slice(&string("/C:/kept"));
    expect(request(&mut server).await, 0xFC00_0102, list_kept);
    server.write_all(&list_reply(&[])).await.unwrap();
    expect(request(&mut server).await, 0xFC00_0113, string("/C:/kept"));
    server.write_all(&reply(0xFC00_0114)).await.unwrap();
    expect(request(&mut server).await, 0xFC00_0111, string("/C:/kept"));
    let mut failed = reply(0xFC00_0119);
    failed.extend_from_slice(&string("Directory already exists"));
    server.write_all(&failed).await.unwrap();

    tokio::time::timeout(Duration::from_secs(10), client_side).await.unwrap().unwrap();
    session.stop.stop();
}
