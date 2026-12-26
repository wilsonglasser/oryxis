#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use serde_json::{json, Value};
    use tempfile::NamedTempFile;

    use oryxis_core::models::connection::Connection;
    use oryxis_core::models::group::Group;
    use oryxis_core::models::key::{KeyAlgorithm, SshKey};
    use oryxis_vault::VaultStore;

    use crate::handlers::{dial_signature, resolve_dial_plan, reuse_signature};
    use crate::server::Server;
    use crate::stdio;
    use crate::tools::tool_definitions;

    /// A cancel handle nobody will ever pull.
    fn no_cancel() -> tokio::sync::watch::Receiver<bool> {
        let (tx, rx) = tokio::sync::watch::channel(false);
        std::mem::forget(tx);
        rx
    }

    /// A saved host the user has opened to MCP; new ones start closed.
    fn exposed_host(label: &str, hostname: &str) -> Connection {
        let mut conn = Connection::new(label, hostname);
        conn.mcp_enabled = true;
        conn
    }

    fn test_vault() -> VaultStore {
        let tmp = NamedTempFile::new().unwrap();
        let path = tmp.path().to_path_buf();
        std::mem::forget(tmp);
        let mut vault = VaultStore::open(&path).unwrap();
        vault.set_master_password("test").unwrap();
        let _ = vault.set_setting("mcp_server_enabled", "true");
        vault
    }

    /// A host behind a bastion that sits behind another bastion dials
    /// the whole route over MCP, the way a tab does: the chain is
    /// expanded (issue #184), and every hop carries its own credentials,
    /// not the target's. A bastion need not be exposed to MCP itself.
    #[tokio::test]
    async fn a_jump_route_is_resolved_with_each_hops_credentials() {
        let vault = test_vault();
        let outer = exposed_host("outer", "outer.example");
        let mut inner = exposed_host("inner", "inner.example");
        inner.jump_chain = vec![outer.id];
        let mut target = exposed_host("target", "target.example");
        target.jump_chain = vec![inner.id];
        target.mcp_enabled = true;
        vault.save_connection(&outer, Some("outer-pw")).unwrap();
        vault.save_connection(&inner, Some("inner-pw")).unwrap();
        vault.save_connection(&target, Some("target-pw")).unwrap();
        vault.set_connection_totp_secret(&target.id, Some("JBSWY3DPEHPK3PXP")).unwrap();
        vault.set_connection_totp_secret(&inner.id, Some("GEZDGNBVGY3TQOJQ")).unwrap();

        let Ok(plan) = resolve_dial_plan(&vault, target.id, Default::default()) else {
            panic!("the target is exposed to MCP and must resolve");
        };
        assert_eq!(plan.auth_conn.jump_chain, vec![outer.id, inner.id]);
        assert_eq!(plan.password.as_deref(), Some("target-pw"));
        let resolver = plan.resolver.expect("a routed host carries a resolver");
        let hops: Vec<uuid::Uuid> = resolver.connections.iter().map(|c| c.id).collect();
        assert_eq!(hops, vec![outer.id, inner.id]);
        assert_eq!(resolver.passwords.get(&outer.id).map(String::as_str), Some("outer-pw"));
        assert_eq!(resolver.passwords.get(&inner.id).map(String::as_str), Some("inner-pw"));
        // Each hop carries its own second factor, and only its own: the
        // target's secret never lands on a bastion.
        assert_eq!(
            resolver.totp_secrets.get(&inner.id).map(String::as_str),
            Some("GEZDGNBVGY3TQOJQ")
        );
        assert!(!resolver.totp_secrets.contains_key(&outer.id));
        assert!(!resolver.totp_secrets.values().any(|s| s == "JBSWY3DPEHPK3PXP"));

        // A direct host needs no resolver at all.
        let mut direct = exposed_host("direct", "direct.example");
        direct.mcp_enabled = true;
        vault.save_connection(&direct, None).unwrap();
        let Ok(plan) = resolve_dial_plan(&vault, direct.id, Default::default()) else {
            panic!("the direct host must resolve");
        };
        assert!(plan.resolver.is_none());
    }

    #[test]
    fn tool_definitions_lists_every_tool() {
        let tools = tool_definitions();
        assert_eq!(tools.len(), 11);
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"list_vaults"));
        for tool in tools.iter().filter(|t| t["name"] != "list_vaults") {
            assert!(
                tool["inputSchema"]["properties"]["vault"].is_object(),
                "{} takes no vault",
                tool["name"]
            );
        }
        assert!(names.contains(&"accept_host_key"));
        assert!(names.contains(&"create_host"));
        assert!(names.contains(&"update_host"));
        assert!(names.contains(&"list_hosts"));
        assert!(names.contains(&"get_host"));
        assert!(names.contains(&"ssh_execute"));
        assert!(names.contains(&"sftp_upload"));
        assert!(names.contains(&"sftp_download"));
        assert!(names.contains(&"list_groups"));
        assert!(names.contains(&"list_keys"));
    }

    /// `sftp_upload` end to end against a real sshd, named the way
    /// `oryxis-ssh`'s SFTP suite names one: `ORYXIS_TEST_SSH=user@host:port`
    /// and `ORYXIS_TEST_SSH_KEY=<private key>` (a user-mode `sshd -f` on a
    /// high port is enough). Ignored by default:
    /// `cargo test -p oryxis-mcp sftp_upload_ -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn sftp_upload_sends_a_file_whole_and_replaces_one_only_when_asked() {
        use oryxis_core::models::connection::AuthMethod;

        let target = std::env::var("ORYXIS_TEST_SSH").expect("ORYXIS_TEST_SSH=user@host:port");
        let key_path = std::env::var("ORYXIS_TEST_SSH_KEY").expect("ORYXIS_TEST_SSH_KEY=<private key>");
        let (user, rest) = target.split_once('@').unwrap();
        let (host, port) = rest.rsplit_once(':').unwrap();
        let pem = std::fs::read_to_string(&key_path).unwrap();

        let server = Server::new(test_vault());
        server.vault().set_setting(crate::transfer::ALLOW_TRANSFERS_SETTING, "true").unwrap();
        let key = SshKey::new("qa", KeyAlgorithm::Ed25519);
        server.vault().save_key(&key, Some(&pem)).unwrap();
        let mut conn = exposed_host("qa", host);
        conn.port = port.parse().unwrap();
        conn.username = Some(user.to_string());
        conn.auth_method = AuthMethod::Key;
        conn.key_id = Some(key.id);
        conn.mcp_enabled = true;
        server.vault().save_connection(&conn, None).unwrap();

        async fn call(server: &Server, tool: &str, args: Value) -> (bool, String) {
            let params = json!({ "name": tool, "arguments": args });
            // Boxed: every call's state inline would overflow the test
            // thread's stack in a debug build.
            let resp = Box::pin(server.handle_request("tools/call", json!(1), Some(&params), no_cancel())).await;
            let result = resp.result.unwrap();
            (
                result["isError"].as_bool().unwrap_or(false),
                result["content"][0]["text"].as_str().unwrap().to_string(),
            )
        }

        // 3 MiB plus a tail, so the windowed path and a partial last
        // window both run.
        let bytes: Vec<u8> = (0..(3 * 1024 * 1024 + 4099)).map(|i| (i % 251) as u8).collect();
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("payload.bin");
        std::fs::write(&local, &bytes).unwrap();
        let remote = format!("/tmp/oryxis-mcp-upload-{}.bin", uuid::Uuid::new_v4().simple());
        let upload = |overwrite: bool| {
            json!({
                "id": conn.id.to_string(),
                "local_path": local.to_string_lossy(),
                "remote_path": remote,
                "overwrite": overwrite,
            })
        };

        // A server not yet trusted is refused with what to pin.
        let (err, text) = call(&server, "sftp_upload", upload(false)).await;
        if err {
            assert!(text.contains("Host key not trusted"), "{text}");
            let refusal = server.served()[0]
                .refusals
                .for_endpoints(&[(host.to_string(), conn.port)])
                .pop()
                .expect("the refusal was recorded");
            let (err, text) = call(
                &server,
                "accept_host_key",
                json!({
                    "host": refusal.host, "port": refusal.port,
                    "key_type": refusal.key_type, "fingerprint": refusal.fingerprint,
                }),
            )
            .await;
            assert!(!err, "{text}");
            let (err, text) = call(&server, "sftp_upload", upload(false)).await;
            assert!(!err, "{text}");
        }

        let (err, text) = call(
            &server,
            "ssh_execute",
            json!({ "id": conn.id.to_string(), "command": format!("wc -c < {remote}; tail -c 3 {remote} | od -An -tu1") }),
        )
        .await;
        assert!(!err, "{text}");
        let out: Value = serde_json::from_str(&text).unwrap();
        let stdout = out["stdout"].as_str().unwrap();
        let tail: Vec<String> = bytes[bytes.len() - 3..].iter().map(u8::to_string).collect();
        assert!(stdout.starts_with(&format!("{}\n", bytes.len())), "{stdout}");
        assert_eq!(stdout.lines().nth(1).unwrap().split_whitespace().collect::<Vec<_>>(), tail);

        // Already there: refused unless asked, and a replacement keeps the
        // bits the file had.
        let (err, text) = call(&server, "sftp_upload", upload(false)).await;
        assert!(err && text.contains("overwrite: true"), "{text}");
        let (err, text) = call(
            &server,
            "ssh_execute",
            json!({ "id": conn.id.to_string(), "command": format!("chmod 640 {remote}") }),
        )
        .await;
        assert!(!err, "{text}");
        let (err, text) = call(&server, "sftp_upload", upload(true)).await;
        assert!(!err, "{text}");
        let answer: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(answer["replaced"], true);
        assert_eq!(answer["mode"], "640");
        assert_eq!(answer["bytes"], bytes.len());

        // A directory as the destination keeps the local name.
        let (err, text) = call(
            &server,
            "sftp_upload",
            json!({ "id": conn.id.to_string(), "local_path": local.to_string_lossy(), "remote_path": "/tmp/" }),
        )
        .await;
        let landed = serde_json::from_str::<Value>(&text).ok();
        let _ = call(
            &server,
            "ssh_execute",
            json!({ "id": conn.id.to_string(), "command": format!("rm -f {remote} /tmp/payload.bin") }),
        )
        .await;
        assert!(!err, "{text}");
        assert_eq!(landed.unwrap()["remote_path"], "/tmp/payload.bin");

        // A directory that refuses new files over a target this login can
        // write takes the bytes in place, and says so.
        let locked = format!("/tmp/oryxis-mcp-locked-{}", uuid::Uuid::new_v4().simple());
        let (err, text) = call(
            &server,
            "ssh_execute",
            json!({ "id": conn.id.to_string(), "command": format!("mkdir {locked} && : > {locked}/f && chmod 666 {locked}/f && chmod 555 {locked}") }),
        )
        .await;
        assert!(!err, "{text}");
        let (err, text) = call(
            &server,
            "sftp_upload",
            json!({ "id": conn.id.to_string(), "local_path": local.to_string_lossy(), "remote_path": format!("{locked}/f"), "overwrite": true }),
        )
        .await;
        let in_place = serde_json::from_str::<Value>(&text).ok();
        let (_, size) = call(
            &server,
            "ssh_execute",
            json!({ "id": conn.id.to_string(), "command": format!("wc -c < {locked}/f; chmod 755 {locked}; rm -rf {locked}") }),
        )
        .await;
        assert!(!err, "{text}");
        let in_place = in_place.unwrap();
        assert_eq!(in_place["in_place"], true, "{in_place}");
        assert!(in_place.get("mode").is_none(), "a file written in place keeps its bits untouched");
        let size: Value = serde_json::from_str(&size).unwrap();
        assert!(size["stdout"].as_str().unwrap().starts_with(&bytes.len().to_string()), "{size}");

        // Cancelled mid-flight: nothing under the name, no scratch left.
        let big = dir.path().join("big.bin");
        std::fs::File::create(&big).unwrap().set_len(1 << 30).unwrap();
        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let params = json!({ "name": "sftp_upload", "arguments": {
            "id": conn.id.to_string(), "local_path": big.to_string_lossy(), "remote_path": remote,
        }});
        let flip = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let _ = cancel_tx.send(true);
        });
        let resp = Box::pin(server.handle_request("tools/call", json!(2), Some(&params), cancel_rx)).await;
        flip.await.unwrap();
        let text = resp.result.unwrap()["content"][0]["text"].as_str().unwrap().to_string();
        assert!(text.contains("cancelled") && text.contains("nothing was written"), "{text}");
        let (err, text) = call(
            &server,
            "ssh_execute",
            json!({ "id": conn.id.to_string(), "command": format!("ls -a /tmp | grep -c oryxis-mcp-upload- ; ls {remote} 2>&1") }),
        )
        .await;
        assert!(!err, "{text}");
        let out: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(out["stdout"].as_str().unwrap().lines().next(), Some("0"), "{text}");

        // Switched off, the tool refuses before touching anything.
        server.vault().set_setting(crate::transfer::ALLOW_TRANSFERS_SETTING, "false").unwrap();
        let (err, text) = call(&server, "sftp_upload", upload(true)).await;
        assert!(err && text.contains("File transfers over MCP are off"), "{text}");
    }

    /// `sftp_download` end to end against a real sshd, set up like the
    /// upload test above: `ORYXIS_TEST_SSH=user@host:port` and
    /// `ORYXIS_TEST_SSH_KEY=<private key>`. Ignored by default:
    /// `cargo test -p oryxis-mcp sftp_download_ -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn sftp_download_saves_a_file_whole_and_replaces_one_only_when_asked() {
        use oryxis_core::models::connection::AuthMethod;

        let target = std::env::var("ORYXIS_TEST_SSH").expect("ORYXIS_TEST_SSH=user@host:port");
        let key_path = std::env::var("ORYXIS_TEST_SSH_KEY").expect("ORYXIS_TEST_SSH_KEY=<private key>");
        let (user, rest) = target.split_once('@').unwrap();
        let (host, port) = rest.rsplit_once(':').unwrap();
        let pem = std::fs::read_to_string(&key_path).unwrap();

        let server = Server::new(test_vault());
        let key = SshKey::new("qa", KeyAlgorithm::Ed25519);
        server.vault().save_key(&key, Some(&pem)).unwrap();
        let mut conn = exposed_host("qa", host);
        conn.port = port.parse().unwrap();
        conn.username = Some(user.to_string());
        conn.auth_method = AuthMethod::Key;
        conn.key_id = Some(key.id);
        conn.mcp_enabled = true;
        server.vault().save_connection(&conn, None).unwrap();

        async fn call(server: &Server, tool: &str, args: Value) -> (bool, String) {
            let params = json!({ "name": tool, "arguments": args });
            let resp = Box::pin(server.handle_request("tools/call", json!(1), Some(&params), no_cancel())).await;
            let result = resp.result.unwrap();
            (
                result["isError"].as_bool().unwrap_or(false),
                result["content"][0]["text"].as_str().unwrap().to_string(),
            )
        }
        let exec = |command: String| json!({ "id": conn.id.to_string(), "command": command });

        let dir = tempfile::tempdir().unwrap();
        let remote = format!("/tmp/oryxis-mcp-download-{}.bin", uuid::Uuid::new_v4().simple());
        let download = |local: String, overwrite: bool| {
            json!({
                "id": conn.id.to_string(),
                "remote_path": remote,
                "local_path": local,
                "overwrite": overwrite,
            })
        };
        let into_dir = format!("{}/", dir.path().display());

        // Off by default, and refused before the host is touched.
        let (err, text) = call(&server, "sftp_download", download(into_dir.clone(), false)).await;
        assert!(err && text.contains("File downloads over MCP are off"), "{text}");
        server.vault().set_setting(crate::download::ALLOW_DOWNLOADS_SETTING, "true").unwrap();

        // 3 MiB plus a tail, written on the host; a host not yet trusted
        // is pinned the way the upload test does it.
        // Content the test can rebuild here byte for byte: `yes` repeats
        // its line, so the file is that line over and over, cut short.
        let len = 3 * 1024 * 1024 + 4099;
        let make = format!("yes 0123456789abcdef | head -c {len} > {remote}");
        let expected: Vec<u8> = b"0123456789abcdef\n".iter().copied().cycle().take(len).collect();
        let (mut err, mut text) = call(&server, "ssh_execute", exec(make.clone())).await;
        if err {
            assert!(text.contains("Host key not trusted"), "{text}");
            let refusal = server.served()[0]
                .refusals
                .for_endpoints(&[(host.to_string(), conn.port)])
                .pop()
                .expect("the refusal was recorded");
            let (e, t) = call(
                &server,
                "accept_host_key",
                json!({
                    "host": refusal.host, "port": refusal.port,
                    "key_type": refusal.key_type, "fingerprint": refusal.fingerprint,
                }),
            )
            .await;
            assert!(!e, "{t}");
            (err, text) = call(&server, "ssh_execute", exec(make)).await;
        }
        assert!(!err, "{text}");

        // Into a directory: the remote name, whole.
        let (err, text) = call(&server, "sftp_download", download(into_dir.clone(), false)).await;
        assert!(!err, "{text}");
        let answer: Value = serde_json::from_str(&text).unwrap();
        let name = remote.rsplit('/').next().unwrap();
        let saved = dir.path().join(name);
        assert_eq!(answer["local_path"], saved.to_string_lossy().as_ref());
        assert_eq!(answer["replaced"], false);
        assert!(std::fs::read(&saved).unwrap() == expected, "the saved bytes differ");

        // Already there: refused unless asked, then replaced whole.
        let (err, text) = call(&server, "sftp_download", download(into_dir.clone(), false)).await;
        assert!(err && text.contains("overwrite: true"), "{text}");
        std::fs::write(&saved, b"stale").unwrap();
        let (err, text) = call(&server, "sftp_download", download(saved.to_string_lossy().into_owned(), true)).await;
        assert!(!err, "{text}");
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["replaced"], true);
        assert!(std::fs::read(&saved).unwrap() == expected, "the replaced bytes differ");

        // A directory or a missing file on the host, and a local directory
        // that does not exist, are refused with what is wrong.
        let (err, text) = call(
            &server,
            "sftp_download",
            json!({ "id": conn.id.to_string(), "remote_path": "/tmp", "local_path": into_dir }),
        )
        .await;
        assert!(err && text.contains("is a directory on the host"), "{text}");
        let (err, text) = call(
            &server,
            "sftp_download",
            json!({ "id": conn.id.to_string(), "remote_path": format!("{remote}.missing"), "local_path": into_dir }),
        )
        .await;
        assert!(err && text.contains("does not exist on the host"), "{text}");
        let (err, text) = call(
            &server,
            "sftp_download",
            download(format!("{}/no/such/dir/x.bin", dir.path().display()), false),
        )
        .await;
        assert!(err && text.contains("is not a directory here"), "{text}");

        // Cancelled mid-flight: the local name untouched, no scratch left.
        let big_remote = format!("/tmp/oryxis-mcp-download-big-{}.bin", uuid::Uuid::new_v4().simple());
        let (err, text) = call(&server, "ssh_execute", exec(format!("head -c 1073741824 /dev/zero > {big_remote}"))).await;
        assert!(!err, "{text}");
        let big_local = dir.path().join("big.bin");
        let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
        let params = json!({ "name": "sftp_download", "arguments": {
            "id": conn.id.to_string(), "remote_path": big_remote, "local_path": big_local.to_string_lossy(),
        }});
        let flip = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let _ = cancel_tx.send(true);
        });
        let resp = Box::pin(server.handle_request("tools/call", json!(2), Some(&params), cancel_rx)).await;
        flip.await.unwrap();
        let text = resp.result.unwrap()["content"][0]["text"].as_str().unwrap().to_string();
        let _ = call(&server, "ssh_execute", exec(format!("rm -f {remote} {big_remote}"))).await;
        assert!(text.contains("cancelled") && text.contains("nothing was written"), "{text}");
        assert!(!big_local.exists());
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".oryxis-part"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[tokio::test]
    async fn initialize_returns_server_info() {
        let server = Server::new(test_vault());
        let resp = server.handle_request("initialize", json!(1), None, no_cancel()).await;
        let result = resp.result.unwrap();
        assert_eq!(result["serverInfo"]["name"], "oryxis-mcp");
        assert_eq!(result["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
        // No requested version in params: answer with the latest supported.
        assert_eq!(result["protocolVersion"], "2025-06-18");
        assert!(result["capabilities"]["tools"].is_object());
    }

    #[tokio::test]
    async fn initialize_echoes_supported_requested_version() {
        let server = Server::new(test_vault());
        for requested in ["2024-11-05", "2025-03-26", "2025-06-18"] {
            let params = json!({
                "protocolVersion": requested,
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "1.0"}
            });
            let resp = server.handle_request("initialize", json!(1), Some(&params), no_cancel()).await;
            let result = resp.result.unwrap();
            assert_eq!(result["protocolVersion"], requested);
        }
    }

    #[tokio::test]
    async fn initialize_unknown_version_falls_back_to_latest() {
        let server = Server::new(test_vault());
        let params = json!({
            "protocolVersion": "2099-01-01",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "1.0"}
        });
        let resp = server.handle_request("initialize", json!(1), Some(&params), no_cancel()).await;
        let result = resp.result.unwrap();
        assert_eq!(result["protocolVersion"], "2025-06-18");
    }

    #[tokio::test]
    async fn ping_returns_empty_result() {
        let server = Server::new(test_vault());
        let resp = server.handle_request("ping", json!(11), None, no_cancel()).await;
        assert!(resp.error.is_none());
        let result = resp.result.unwrap();
        assert_eq!(result, json!({}));
    }

    #[tokio::test]
    async fn tools_list_returns_all_tools() {
        let server = Server::new(test_vault());
        let resp = server.handle_request("tools/list", json!(2), None, no_cancel()).await;
        let result = resp.result.unwrap();
        let tools = result["tools"].as_array().unwrap();
        assert_eq!(tools.len(), tool_definitions().len());
    }

    #[tokio::test]
    async fn list_hosts_empty_vault() {
        let server = Server::new(test_vault());
        let resp = server.handle_request(
            "tools/call",
            json!(3),
            Some(&json!({"name": "list_hosts", "arguments": {}})),
            no_cancel(),
        )
        .await;
        let result = resp.result.unwrap();
        let text = result["content"][0]["text"].as_str().unwrap();
        let hosts: Vec<Value> = serde_json::from_str(text).unwrap();
        assert!(hosts.is_empty());
    }

    #[tokio::test]
    async fn list_hosts_returns_mcp_enabled_only() {
        let server = Server::new(test_vault());

        let mut c1 = exposed_host("enabled-host", "10.0.0.1");
        c1.mcp_enabled = true;
        server.vault().save_connection(&c1, None).unwrap();

        let mut c2 = exposed_host("disabled-host", "10.0.0.2");
        c2.mcp_enabled = false;
        server.vault().save_connection(&c2, None).unwrap();

        let resp = server.handle_request(
            "tools/call",
            json!(4),
            Some(&json!({"name": "list_hosts", "arguments": {}})),
            no_cancel(),
        )
        .await;
        let result = resp.result.unwrap();
        let text = result["content"][0]["text"].as_str().unwrap();
        let hosts: Vec<Value> = serde_json::from_str(text).unwrap();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0]["label"], "enabled-host");
    }

    #[tokio::test]
    async fn get_host_returns_details() {
        let server = Server::new(test_vault());
        let conn = exposed_host("my-server", "192.168.1.100");
        server.vault().save_connection(&conn, None).unwrap();

        let resp = server.handle_request(
            "tools/call",
            json!(5),
            Some(&json!({"name": "get_host", "arguments": {"id": conn.id.to_string()}})),
            no_cancel(),
        )
        .await;
        let result = resp.result.unwrap();
        let text = result["content"][0]["text"].as_str().unwrap();
        let host: Value = serde_json::from_str(text).unwrap();
        assert_eq!(host["label"], "my-server");
        assert_eq!(host["hostname"], "192.168.1.100");
        assert_eq!(host["port"], 22);
    }

    /// A host that leaves its user to its folder lists the login the
    /// dial will use beside the (empty) field, and the two tools and the
    /// dial plan give one answer.
    #[tokio::test]
    async fn the_listing_names_the_login_the_dial_uses() {
        let server = Server::new(test_vault());
        let mut group = Group::new("prod");
        group.defaults = Some(oryxis_core::models::group::GroupDefaults {
            username: Some("deploy".into()),
            ..Default::default()
        });
        server.vault().save_group(&group).unwrap();
        let mut inherits = exposed_host("inherits", "10.0.0.1");
        inherits.group_id = Some(group.id);
        inherits.mcp_enabled = true;
        server.vault().save_connection(&inherits, None).unwrap();
        let mut bare = exposed_host("bare", "10.0.0.2");
        bare.mcp_enabled = true;
        server.vault().save_connection(&bare, None).unwrap();

        let resp = server.handle_request(
            "tools/call",
            json!(40),
            Some(&json!({"name": "list_hosts", "arguments": {}})),
            no_cancel(),
        )
        .await;
        let result = resp.result.unwrap();
        let hosts: Vec<Value> =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        let by_label = |label: &str| hosts.iter().find(|h| h["label"] == label).unwrap();
        assert!(by_label("inherits")["username"].is_null());
        assert_eq!(by_label("inherits")["effective_username"], "deploy");
        // Nothing names a user: the engine's fallback, said out loud.
        assert_eq!(by_label("bare")["effective_username"], "root");

        let resp = server.handle_request(
            "tools/call",
            json!(41),
            Some(&json!({"name": "get_host", "arguments": {"id": inherits.id.to_string()}})),
            no_cancel(),
        )
        .await;
        let result = resp.result.unwrap();
        let host: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert!(host["username"].is_null());
        assert_eq!(host["effective_username"], "deploy");

        let Ok(plan) = resolve_dial_plan(&server.vault(), inherits.id, Default::default()) else {
            panic!("the host is exposed to MCP and must resolve");
        };
        assert_eq!(plan.auth_conn.username.as_deref(), Some("deploy"));
    }

    #[tokio::test]
    async fn get_host_not_found() {
        let server = Server::new(test_vault());
        let resp = server.handle_request(
            "tools/call",
            json!(6),
            Some(&json!({"name": "get_host", "arguments": {"id": "00000000-0000-0000-0000-000000000000"}})),
            no_cancel(),
        )
        .await;
        let result = resp.result.unwrap();
        assert!(result["isError"].as_bool().unwrap_or(false));
    }

    #[tokio::test]
    async fn list_groups_works() {
        let server = Server::new(test_vault());
        let g = Group::new("Production");
        server.vault().save_group(&g).unwrap();

        let resp = server.handle_request(
            "tools/call",
            json!(7),
            Some(&json!({"name": "list_groups", "arguments": {}})),
            no_cancel(),
        )
        .await;
        let result = resp.result.unwrap();
        let text = result["content"][0]["text"].as_str().unwrap();
        let groups: Vec<Value> = serde_json::from_str(text).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0]["label"], "Production");
    }

    #[tokio::test]
    async fn list_keys_no_private_data() {
        let server = Server::new(test_vault());
        let key = SshKey::new("my-key", KeyAlgorithm::Ed25519);
        server.vault().save_key(&key, Some("PRIVATE_KEY_DATA")).unwrap();

        let resp = server.handle_request(
            "tools/call",
            json!(8),
            Some(&json!({"name": "list_keys", "arguments": {}})),
            no_cancel(),
        )
        .await;
        let result = resp.result.unwrap();
        let text = result["content"][0]["text"].as_str().unwrap();
        // Verify no private key data leaked
        assert!(!text.contains("PRIVATE_KEY_DATA"));
        let keys: Vec<Value> = serde_json::from_str(text).unwrap();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0]["label"], "my-key");
    }

    #[tokio::test]
    async fn unknown_method_returns_error() {
        let server = Server::new(test_vault());
        let resp = server.handle_request("nonexistent/method", json!(9), None, no_cancel()).await;
        assert!(resp.error.is_some());
        assert_eq!(resp.error.unwrap().code, -32601);
    }

    #[tokio::test]
    async fn unknown_tool_returns_error() {
        let server = Server::new(test_vault());
        let resp = server.handle_request(
            "tools/call",
            json!(10),
            Some(&json!({"name": "nonexistent_tool", "arguments": {}})),
            no_cancel(),
        )
        .await;
        let result = resp.result.unwrap();
        assert!(result["isError"].as_bool().unwrap_or(false));
    }

    #[tokio::test]
    async fn mcp_disabled_rejects_calls() {
        let server = Server::new(test_vault());
        let _ = server.vault().set_setting("mcp_server_enabled", "false");

        let resp = server.handle_request(
            "tools/call",
            json!(11),
            Some(&json!({"name": "list_hosts", "arguments": {}})),
            no_cancel(),
        )
        .await;
        let result = resp.result.unwrap();
        assert!(result["isError"].as_bool().unwrap_or(false));
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("disabled"));
    }

    #[tokio::test]
    async fn list_hosts_filter_by_tag() {
        let server = Server::new(test_vault());

        let mut c1 = exposed_host("web", "10.0.0.1");
        c1.tags = vec!["production".into()];
        server.vault().save_connection(&c1, None).unwrap();

        let mut c2 = exposed_host("db", "10.0.0.2");
        c2.tags = vec!["staging".into()];
        server.vault().save_connection(&c2, None).unwrap();

        let resp = server.handle_request(
            "tools/call",
            json!(12),
            Some(&json!({"name": "list_hosts", "arguments": {"tag": "production"}})),
            no_cancel(),
        )
        .await;
        let result = resp.result.unwrap();
        let text = result["content"][0]["text"].as_str().unwrap();
        let hosts: Vec<Value> = serde_json::from_str(text).unwrap();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0]["label"], "web");
    }

    /// A pooled connection never logs in again, so the pool must not
    /// keep one past a change to the login it was opened with. Each
    /// edit is written the way its writer writes it (the row saved with
    /// `updated_at` moved on), and each re-signs the next call's plan:
    /// the identity's password, the hop's key, the folder's default
    /// identity, the identity removed. The narrow updates every connect
    /// makes (recency, detected OS) do not.
    #[tokio::test]
    async fn a_change_to_the_login_re_signs_the_plan() {
        use oryxis_core::models::identity::Identity;
        let vault = test_vault();
        let later = |at: chrono::DateTime<chrono::Utc>| at + chrono::Duration::seconds(1);

        let mut identity = Identity::new("deploy");
        vault.save_identity(&identity, Some("old-pw")).unwrap();
        let mut ops = Identity::new("ops");
        vault.save_identity(&ops, Some("ops-pw")).unwrap();
        let mut folder = Group::new("prod");
        vault.save_group(&folder).unwrap();
        let mut hop_key = SshKey::new("bastion", KeyAlgorithm::Ed25519);
        vault.save_key(&hop_key, Some("hop-pem-1")).unwrap();
        let mut bastion = exposed_host("bastion", "bastion.example");
        bastion.key_id = Some(hop_key.id);
        vault.save_connection(&bastion, None).unwrap();
        let mut target = exposed_host("target", "target.example");
        target.identity_id = Some(identity.id);
        target.group_id = Some(folder.id);
        target.jump_chain = vec![bastion.id];
        target.mcp_enabled = true;
        vault.save_connection(&target, None).unwrap();

        let signature = |vault: &VaultStore| match resolve_dial_plan(vault, target.id, Default::default()) {
            Ok(plan) => plan.signature,
            Err(_) => panic!("the target is exposed to MCP and must resolve"),
        };
        let mut before = signature(&vault);
        assert_eq!(signature(&vault), before, "two reads of the same rows signed differently");

        vault.mark_connection_used(&target.id, chrono::Utc::now()).unwrap();
        vault.set_detected_os(&target.id, Some("linux")).unwrap();
        assert_eq!(signature(&vault), before, "a connect's own stamps re-signed the plan");

        identity.updated_at = later(identity.updated_at);
        vault.save_identity(&identity, Some("new-pw")).unwrap();
        let now = signature(&vault);
        assert_ne!(now, before, "the identity's new password kept the pooled login");
        before = now;

        hop_key.updated_at = later(hop_key.updated_at);
        vault.save_key(&hop_key, Some("hop-pem-2")).unwrap();
        let now = signature(&vault);
        assert_ne!(now, before, "the hop's rewritten key kept the pooled login");
        before = now;

        folder.defaults = Some(oryxis_core::models::GroupDefaults {
            identity_id: Some(ops.id),
            ..Default::default()
        });
        folder.updated_at = later(folder.updated_at);
        vault.save_group(&folder).unwrap();
        let now = signature(&vault);
        assert_ne!(now, before, "the folder's new default identity kept the pooled login");
        before = now;

        ops.updated_at = later(ops.updated_at);
        vault.save_identity(&ops, Some("ops-pw-2")).unwrap();
        let now = signature(&vault);
        assert_ne!(now, before, "the folder identity's new password kept the pooled login");
        before = now;

        vault.delete_identity(&identity.id).unwrap();
        assert_ne!(signature(&vault), before, "removing the identity kept the pooled login");
    }

    #[test]
    fn dial_signature_ignores_recency_and_detection() {
        let mut a = exposed_host("web", "10.0.0.1");
        let before = dial_signature(&a);
        // The two narrow updates the app makes on every connect.
        a.last_used = Some(chrono::Utc::now());
        a.detected_os = Some("linux".into());
        a.updated_at = chrono::Utc::now();
        a.notes = Some("edited".into());
        assert_eq!(dial_signature(&a), before);
    }

    #[test]
    fn dial_signature_follows_the_dial_fields() {
        let base = exposed_host("web", "10.0.0.1");
        let before = dial_signature(&base);

        let mut moved = base.clone();
        moved.hostname = "10.0.0.2".into();
        assert_ne!(dial_signature(&moved), before);

        let mut reported = base.clone();
        reported.port = 2222;
        assert_ne!(dial_signature(&reported), before);

        let mut renamed = base.clone();
        renamed.username = Some("deploy".into());
        assert_ne!(dial_signature(&renamed), before);

        let mut rekeyed = base.clone();
        rekeyed.key_id = Some(uuid::Uuid::new_v4());
        assert_ne!(dial_signature(&rekeyed), before);

        let mut hopped = base.clone();
        hopped.jump_chain = vec![uuid::Uuid::new_v4()];
        assert_ne!(dial_signature(&hopped), before);
    }

    fn pin(host: &str, port: u16, key_type: &str, fingerprint: &str) -> oryxis_core::models::KnownHost {
        let now = chrono::Utc::now();
        oryxis_core::models::KnownHost {
            id: uuid::Uuid::new_v4(),
            hostname: host.into(),
            port,
            key_type: key_type.into(),
            fingerprint: fingerprint.into(),
            first_seen: now,
            last_seen: now,
            updated_at: now,
        }
    }

    /// Withdrawing trust from a route stops the pool reusing a
    /// connection dialled under it: removing or replacing the host's
    /// pin, or revoking its command proxy. An unrelated pin does not.
    #[test]
    fn reuse_signature_follows_the_trust_the_dial_needed() {
        use oryxis_core::models::connection::{proxy_command_fingerprint, ProxyConfig, ProxyType};
        use std::collections::HashSet;

        let conn = exposed_host("web", "10.0.0.1");
        let pins = vec![pin("10.0.0.1", 22, "ssh-ed25519", "SHA256:aaa")];
        let none = HashSet::new();
        let before = reuse_signature(&conn, &[], &pins, &none, None, 0);

        let mut other = pins.clone();
        other.push(pin("10.0.0.9", 22, "ssh-ed25519", "SHA256:zzz"));
        assert_eq!(reuse_signature(&conn, &[], &other, &none, None, 0), before);

        assert_ne!(reuse_signature(&conn, &[], &[], &none, None, 0), before, "pin removed");
        let changed = vec![pin("10.0.0.1", 22, "ssh-ed25519", "SHA256:bbb")];
        assert_ne!(reuse_signature(&conn, &[], &changed, &none, None, 0), before, "pin replaced");

        let line = "ssh -W %h:%p bastion";
        let mut proxied = conn.clone();
        proxied.proxy = Some(ProxyConfig {
            proxy_type: ProxyType::Command(line.into()),
            host: String::new(),
            port: 0,
            username: None,
            password: None,
        });
        let trusted: HashSet<String> = [proxy_command_fingerprint(line)].into();
        assert_ne!(
            reuse_signature(&proxied, &[], &pins, &trusted, None, 0),
            reuse_signature(&proxied, &[], &pins, &none, None, 0),
            "revoking the command proxy"
        );
    }

    /// With a jump route the engine dials through the FIRST hop's proxy,
    /// so revoking that hop's command line must withdraw the route too.
    #[test]
    fn reuse_signature_follows_the_first_hops_command_proxy() {
        use oryxis_core::models::connection::{proxy_command_fingerprint, ProxyConfig, ProxyType};
        use std::collections::HashSet;

        let conn = exposed_host("db", "10.0.0.1");
        let hops = [("bastion.example", 22u16)];
        let line = "ssh -W %h:%p jumpbox";
        let hop_proxy = ProxyConfig {
            proxy_type: ProxyType::Command(line.into()),
            host: String::new(),
            port: 0,
            username: None,
            password: None,
        };
        let none = HashSet::new();
        let trusted: HashSet<String> = [proxy_command_fingerprint(line)].into();
        assert_ne!(
            reuse_signature(&conn, &hops, &[], &trusted, Some(&hop_proxy), 0),
            reuse_signature(&conn, &hops, &[], &none, Some(&hop_proxy), 0),
            "revoking the first hop's command proxy"
        );
        // A route whose first hop has no command proxy is unaffected by
        // the approval list.
        assert_eq!(
            reuse_signature(&conn, &hops, &[], &trusted, None, 0),
            reuse_signature(&conn, &hops, &[], &none, None, 0),
        );
    }

    /// A pin withdrawn from a bastion of the jump chain withdraws the
    /// route too; a pin of a host that is not on the route does not.
    #[test]
    fn reuse_signature_follows_the_pins_of_every_hop() {
        use std::collections::HashSet;

        let conn = exposed_host("db", "10.0.0.1");
        let hops = [("bastion.example", 22u16)];
        let none = HashSet::new();
        let pins = vec![
            pin("10.0.0.1", 22, "ssh-ed25519", "SHA256:aaa"),
            pin("bastion.example", 22, "ssh-ed25519", "SHA256:bbb"),
        ];
        let before = reuse_signature(&conn, &hops, &pins, &none, None, 0);
        let mut unrelated = pins.clone();
        unrelated.push(pin("elsewhere", 22, "ssh-ed25519", "SHA256:zzz"));
        assert_eq!(reuse_signature(&conn, &hops, &unrelated, &none, None, 0), before);
        let bastion_gone = vec![pin("10.0.0.1", 22, "ssh-ed25519", "SHA256:aaa")];
        assert_ne!(
            reuse_signature(&conn, &hops, &bastion_gone, &none, None, 0),
            before,
            "bastion pin removed"
        );
        let bastion_changed = vec![
            pin("10.0.0.1", 22, "ssh-ed25519", "SHA256:aaa"),
            pin("bastion.example", 22, "ssh-ed25519", "SHA256:ccc"),
        ];
        assert_ne!(
            reuse_signature(&conn, &hops, &bastion_changed, &none, None, 0),
            before,
            "bastion pin replaced"
        );
    }

    async fn send(w: &mut tokio::io::DuplexStream, v: Value) {
        use tokio::io::AsyncWriteExt;
        w.write_all(format!("{}\n", v).as_bytes()).await.unwrap();
    }

    async fn next_json(
        lines: &mut tokio::io::Lines<tokio::io::BufReader<tokio::io::DuplexStream>>,
        within: std::time::Duration,
    ) -> Option<Value> {
        match tokio::time::timeout(within, lines.next_line()).await {
            Ok(Ok(Some(line))) => Some(serde_json::from_str(&line).unwrap()),
            Ok(_) => panic!("output closed"),
            Err(_) => None,
        }
    }

    /// The property the loop exists for: a tool call stuck in its dial
    /// leaves the pipe free. A `ping` sent behind it answers at once, a
    /// cancel for it is honoured (no response ever goes out for that
    /// id), and the loop keeps serving afterwards.
    #[tokio::test]
    async fn a_dial_in_flight_does_not_block_the_loop_and_a_cancel_silences_it() {
        use std::sync::Arc;
        use tokio::io::AsyncBufReadExt;

        let server = Server::new(test_vault());
        // Listening but never speaking: the TCP handshake completes and
        // the dial then waits on an SSH banner that never comes.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut conn = exposed_host("silent", "127.0.0.1");
        conn.port = port;
        conn.mcp_enabled = true;
        server.vault().save_connection(&conn, None).unwrap();

        let (mut client_w, server_r) = tokio::io::duplex(1 << 16);
        let (server_w, client_r) = tokio::io::duplex(1 << 16);
        let loop_task = tokio::spawn(stdio::serve(Arc::clone(&server), server_r, server_w));
        let mut lines = tokio::io::BufReader::new(client_r).lines();

        send(
            &mut client_w,
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "ssh_execute", "arguments": {
                    "id": conn.id.to_string(), "command": "echo hello"
                }}
            }),
        )
        .await;
        send(&mut client_w, json!({"jsonrpc": "2.0", "id": 2, "method": "ping"})).await;

        let pong = next_json(&mut lines, std::time::Duration::from_secs(3))
            .await
            .expect("ping answered while a dial is in flight");
        assert_eq!(pong["id"], 2);
        assert_eq!(pong["result"], json!({}));

        send(
            &mut client_w,
            json!({
                "jsonrpc": "2.0", "method": "notifications/cancelled",
                "params": {"requestId": 1, "reason": "user gave up"}
            }),
        )
        .await;
        // Nothing for the cancelled call, in either direction.
        assert!(
            next_json(&mut lines, std::time::Duration::from_secs(2)).await.is_none(),
            "a cancelled request must not be answered"
        );

        send(&mut client_w, json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"})).await;
        let listed = next_json(&mut lines, std::time::Duration::from_secs(3))
            .await
            .expect("the loop keeps serving after a cancel");
        assert_eq!(listed["id"], 3);
        assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), tool_definitions().len());

        // A line that is not JSON gets the parse error, and nothing else
        // is disturbed by it.
        use tokio::io::AsyncWriteExt;
        client_w.write_all(b"not json\n").await.unwrap();
        let parse = next_json(&mut lines, std::time::Duration::from_secs(3))
            .await
            .expect("parse errors are answered");
        assert_eq!(parse["error"]["code"], -32700);

        drop(client_w);
        tokio::time::timeout(std::time::Duration::from_secs(5), loop_task)
            .await
            .expect("the loop ends when its input closes")
            .unwrap();
        drop(listener);
    }
    /// A client that writes and closes its end at once still reads the
    /// answers: EOF flushes the writer instead of aborting it.
    #[tokio::test]
    async fn answers_queued_at_eof_still_go_out() {
        use std::sync::Arc;
        use tokio::io::AsyncBufReadExt;

        let server = Server::new(test_vault());
        let (mut client_w, server_r) = tokio::io::duplex(1 << 16);
        let (server_w, client_r) = tokio::io::duplex(1 << 16);
        let loop_task = tokio::spawn(stdio::serve(Arc::clone(&server), server_r, server_w));
        send(&mut client_w, json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})).await;
        send(&mut client_w, json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).await;
        drop(client_w);
        tokio::time::timeout(std::time::Duration::from_secs(5), loop_task)
            .await
            .expect("the loop ends when its input closes")
            .unwrap();
        let mut lines = tokio::io::BufReader::new(client_r).lines();
        let mut ids = Vec::new();
        while let Ok(Some(line)) = lines.next_line().await {
            let v: Value = serde_json::from_str(&line).unwrap();
            ids.push(v["id"].as_i64().unwrap());
        }
        ids.sort_unstable();
        assert_eq!(ids, vec![1, 2]);
    }

    // ── accept_host_key ──

    async fn call(server: &Server, name: &str, args: Value) -> (bool, String) {
        let resp = server
            .handle_request(
                "tools/call",
                json!(9),
                Some(&json!({"name": name, "arguments": args})),
                no_cancel(),
            )
            .await;
        let result = resp.result.unwrap();
        let is_error = result["isError"].as_bool().unwrap_or(false);
        (is_error, result["content"][0]["text"].as_str().unwrap().to_string())
    }

    /// A key the dial refused as unknown is pinned with the exact values
    /// the refusal recorded, once; the pin lands in the vault and the
    /// second call is an idempotent yes.
    #[tokio::test]
    async fn an_unknown_key_the_dial_refused_can_be_pinned_once() {
        let server = Server::new(test_vault());
        server
            .refusals()
            .record("10.0.0.5", 22, "ssh-ed25519", "SHA256:abc", None);
        let args = json!({"host": "10.0.0.5", "port": 22, "key_type": "ssh-ed25519", "fingerprint": "SHA256:abc"});
        let (err, text) = call(&server, "accept_host_key", args.clone()).await;
        assert!(!err, "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["pinned"], true);
        assert_eq!(v["already_pinned"], false);
        let pins = server.vault().list_known_hosts().unwrap();
        assert_eq!(pins.len(), 1);
        assert_eq!(pins[0].fingerprint, "SHA256:abc");
        assert_eq!(pins[0].key_type, "ssh-ed25519");

        // The refusal is consumed, but the vault row makes a repeat a yes.
        server
            .refusals()
            .record("10.0.0.5", 22, "ssh-ed25519", "SHA256:abc", None);
        let (err, text) = call(&server, "accept_host_key", args).await;
        assert!(!err, "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["already_pinned"], true);
        assert_eq!(server.vault().list_known_hosts().unwrap().len(), 1);
    }

    /// Only what a refused dial reported: a fingerprint nobody saw, or a
    /// host no dial touched, is turned away and nothing is written.
    #[tokio::test]
    async fn a_key_no_dial_reported_is_refused() {
        let server = Server::new(test_vault());
        let (err, text) = call(
            &server,
            "accept_host_key",
            json!({"host": "10.0.0.5", "port": 22, "key_type": "ssh-ed25519", "fingerprint": "SHA256:abc"}),
        )
        .await;
        assert!(err);
        assert!(text.contains("No refused dial"), "{text}");

        server
            .refusals()
            .record("10.0.0.5", 22, "ssh-ed25519", "SHA256:real", None);
        let (err, text) = call(
            &server,
            "accept_host_key",
            json!({"host": "10.0.0.5", "port": 22, "key_type": "ssh-ed25519", "fingerprint": "SHA256:forged"}),
        )
        .await;
        assert!(err);
        assert!(text.contains("does not match"), "{text}");
        assert!(server.vault().list_known_hosts().unwrap().is_empty());
    }

    /// A key that CHANGED against the vault's pin is never accepted here,
    /// and the pin stays what it was.
    #[tokio::test]
    async fn a_changed_key_is_never_pinned_over_the_old_one() {
        let server = Server::new(test_vault());
        server
            .vault()
            .save_known_host(&pin("10.0.0.5", 22, "ssh-ed25519", "SHA256:old"))
            .unwrap();
        server
            .refusals()
            .record("10.0.0.5", 22, "ssh-ed25519", "SHA256:new", Some(("ssh-ed25519", "SHA256:old")));
        let (err, text) = call(
            &server,
            "accept_host_key",
            json!({"host": "10.0.0.5", "port": 22, "key_type": "ssh-ed25519", "fingerprint": "SHA256:new"}),
        )
        .await;
        assert!(err);
        assert!(text.contains("changed"), "{text}");
        let pins = server.vault().list_known_hosts().unwrap();
        assert_eq!(pins.len(), 1);
        assert_eq!(pins[0].fingerprint, "SHA256:old");
    }

    /// A server that offers a key of ANOTHER type than the pinned one is
    /// changed, not new: the check calls it Changed and records the pin
    /// it disagreed with, and the tool refuses it even if a refusal of
    /// the old shape (Unknown) is on record.
    #[tokio::test]
    async fn a_key_of_another_type_than_the_pin_is_changed() {
        let server = Server::new(test_vault());
        server
            .vault()
            .save_known_host(&pin("10.0.0.5", 22, "ssh-ed25519", "SHA256:real"))
            .unwrap();
        let check = crate::handlers::make_host_key_check(&server.vault(), server.refusals());
        assert!(matches!(
            check("10.0.0.5", 22, "ssh-rsa", "SHA256:mitm"),
            oryxis_ssh::HostKeyStatus::Changed { .. }
        ));
        let r = server.refusals().get("10.0.0.5", 22, "ssh-rsa").unwrap();
        assert_eq!(r.old_key_type.as_deref(), Some("ssh-ed25519"));
        assert_eq!(r.old_fingerprint.as_deref(), Some("SHA256:real"));
        let text = crate::hostkey::describe_refusals(&server.refusals(), &[("10.0.0.5".into(), 22)]).unwrap();
        assert!(text.contains("pins ssh-ed25519 SHA256:real"), "{text}");

        server.refusals().record("10.0.0.5", 22, "ssh-rsa", "SHA256:mitm", None);
        let (err, text) = call(
            &server,
            "accept_host_key",
            json!({"host": "10.0.0.5", "port": 22, "key_type": "ssh-rsa", "fingerprint": "SHA256:mitm"}),
        )
        .await;
        assert!(err);
        assert!(text.contains("changed key"), "{text}");
        assert_eq!(server.vault().list_known_hosts().unwrap().len(), 1);
    }

    /// The vault is re-read at the moment of writing: a pin the app made
    /// meanwhile for a different key wins, the tool does not replace it.
    #[tokio::test]
    async fn a_pin_made_meanwhile_is_not_replaced() {
        let server = Server::new(test_vault());
        server
            .refusals()
            .record("10.0.0.5", 22, "ssh-ed25519", "SHA256:abc", None);
        server
            .vault()
            .save_known_host(&pin("10.0.0.5", 22, "ssh-ed25519", "SHA256:other"))
            .unwrap();
        let (err, text) = call(
            &server,
            "accept_host_key",
            json!({"host": "10.0.0.5", "port": 22, "key_type": "ssh-ed25519", "fingerprint": "SHA256:abc"}),
        )
        .await;
        assert!(err);
        assert!(text.contains("different"), "{text}");
        assert_eq!(server.vault().list_known_hosts().unwrap()[0].fingerprint, "SHA256:other");
    }

    /// What the agent reads after a refused dial: the four values, the
    /// tool to call for an unknown key, and a plain refusal for a changed
    /// one. A dial whose endpoints have no refusal keeps the plain error.
    #[test]
    fn the_refused_dial_answer_names_the_key_and_the_door() {
        let log = crate::hostkey::RefusalLog::default();
        let target = vec![("bastion.example".to_string(), 22), ("10.0.0.5".to_string(), 2222)];
        assert!(crate::hostkey::describe_refusals(&log, &target).is_none());

        log.record("10.0.0.5", 2222, "ssh-ed25519", "SHA256:abc", None);
        let text = crate::hostkey::describe_refusals(&log, &target).unwrap();
        assert!(text.contains("10.0.0.5:2222"), "{text}");
        assert!(text.contains("SHA256:abc"));
        assert!(text.contains("accept_host_key"));
        assert!(text.contains("\"status\": \"unknown\""));
        // A refusal for a host this dial never touched is not reported.
        assert!(!text.contains("bastion.example:22"));

        log.record("bastion.example", 22, "ssh-rsa", "SHA256:new", Some(("ssh-rsa", "SHA256:old")));
        let text = crate::hostkey::describe_refusals(&log, &target).unwrap();
        assert!(text.contains("HOST KEY CHANGED for bastion.example:22"), "{text}");
        assert!(text.contains("SHA256:old") && text.contains("SHA256:new"));
        assert!(text.contains("\"status\": \"changed\""));
    }

    // ── create_host / update_host ──

    fn allow_writes(server: &Server) {
        server
            .vault()
            .set_setting(crate::writes::ALLOW_WRITES_SETTING, "true")
            .unwrap();
    }

    /// Off by default: with the switch off nothing is written, and the
    /// answer says where the switch is.
    #[tokio::test]
    async fn writes_are_off_until_the_user_allows_them() {
        let server = Server::new(test_vault());
        let (err, text) = call(
            &server,
            "create_host",
            json!({"label": "web", "hostname": "10.0.0.1"}),
        )
        .await;
        assert!(err);
        assert!(text.contains("Settings > MCP Server"), "{text}");
        assert!(server.vault().list_connections().unwrap().is_empty());
    }

    /// A created host lands as an SSH row with a fresh stamp, the
    /// password encrypted beside it and never in the answer, and the
    /// answer is get_host's shape.
    #[tokio::test]
    async fn create_host_writes_the_row_and_answers_like_get_host() {
        let server = Server::new(test_vault());
        allow_writes(&server);
        let folder = Group::new("Prod");
        server.vault().save_group(&folder).unwrap();
        let before = chrono::Utc::now();
        let (err, text) = call(
            &server,
            "create_host",
            json!({
                "label": "web", "hostname": "10.0.0.1", "port": 2222,
                "username": "deploy", "auth_method": "password", "password": "s3cret",
                "group": "Prod", "tags": ["web", "prod"], "notes": "made over MCP"
            }),
        )
        .await;
        assert!(!err, "{text}");
        assert!(!text.contains("s3cret"));
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["label"], "web");
        assert_eq!(v["port"], 2222);
        assert_eq!(v["effective_username"], "deploy");
        assert_eq!(v["auth_method"], "Password");
        assert_eq!(v["group_id"], folder.id.to_string());
        let id = uuid::Uuid::parse_str(v["id"].as_str().unwrap()).unwrap();
        let rows = server.vault().list_connections().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].tags, vec!["web", "prod"]);
        assert!(rows[0].updated_at >= before);
        assert!(rows[0].mcp_enabled);
        assert_eq!(
            server.vault().get_connection_password(&id).unwrap().as_deref(),
            Some("s3cret")
        );
    }

    /// A folder is resolved, never created: a typo refuses the write
    /// and names what exists, and no row or folder appears.
    #[tokio::test]
    async fn a_folder_typo_mints_nothing() {
        let server = Server::new(test_vault());
        allow_writes(&server);
        server.vault().save_group(&Group::new("Prod")).unwrap();
        let (err, text) = call(
            &server,
            "create_host",
            json!({"label": "web", "hostname": "10.0.0.1", "group": "Prd"}),
        )
        .await;
        assert!(err);
        assert!(text.contains("Prod"), "{text}");
        assert!(server.vault().list_connections().unwrap().is_empty());
        assert_eq!(server.vault().list_groups().unwrap().len(), 1);
    }

    /// update_host changes only what it is given: the rest of the row,
    /// the stored password included, stays; `null` clears a field, and a
    /// null password clears the stored one.
    /// The host's own fields are readable, a secret one by name only.
    #[tokio::test]
    async fn get_host_lists_the_custom_fields_and_never_a_secret() {
        use oryxis_core::models::{CustomFieldKind, CustomFieldValue};
        let server = Server::new(test_vault());
        let id = {
            let v = server.vault();
            let dc = v.new_custom_field("Datacenter", CustomFieldKind::List).unwrap();
            let pin = v.new_custom_field("Panel PIN", CustomFieldKind::Secret).unwrap();
            v.save_custom_field(&dc).unwrap();
            v.save_custom_field(&pin).unwrap();
            let mut host = mcp_host("web");
            host.custom_fields = vec![
                CustomFieldValue { field_id: pin.id, value: String::new() },
                CustomFieldValue { field_id: dc.id, value: "GRU2".into() },
                CustomFieldValue { field_id: uuid::Uuid::new_v4(), value: "no such field".into() },
            ];
            v.save_connection(&host, None).unwrap();
            v.set_custom_field_secret(&host.id, &pin.id, Some("s3cret-pin")).unwrap();
            host.id
        };
        for (tool, args) in [("get_host", json!({ "id": id })), ("list_hosts", json!({}))] {
            let (err, text) = call(&server, tool, args).await;
            assert!(!err, "{text}");
            assert!(!text.contains("s3cret-pin") && !text.contains("no such field"), "{text}");
            let v: Value = serde_json::from_str(&text).unwrap();
            let host = if v.is_array() { &v[0] } else { &v };
            assert_eq!(
                host["custom_fields"],
                json!([
                    { "name": "Datacenter", "type": "list", "value": "GRU2" },
                    { "name": "Panel PIN", "type": "secret" },
                ])
            );
        }
    }

    #[tokio::test]
    async fn update_host_touches_only_the_fields_given() {
        let server = Server::new(test_vault());
        allow_writes(&server);
        let mut host = exposed_host("web", "10.0.0.1");
        host.username = Some("deploy".into());
        host.notes = Some("keep me".into());
        host.tags = vec!["a".into()];
        server.vault().save_connection(&host, Some("pw")).unwrap();

        let (err, text) = call(
            &server,
            "update_host",
            json!({"id": host.id.to_string(), "label": "web-1", "username": null}),
        )
        .await;
        assert!(!err, "{text}");
        let row = server.vault().list_connections().unwrap().remove(0);
        assert_eq!(row.label, "web-1");
        assert_eq!(row.username, None, "null clears");
        assert_eq!(row.notes.as_deref(), Some("keep me"), "unnamed fields stay");
        assert_eq!(row.tags, vec!["a"]);
        assert_eq!(
            server.vault().get_connection_password(&host.id).unwrap().as_deref(),
            Some("pw"),
            "an absent password keeps the stored one"
        );

        let (err, _) = call(
            &server,
            "update_host",
            json!({"id": host.id.to_string(), "password": null}),
        )
        .await;
        assert!(!err);
        assert_eq!(server.vault().get_connection_password(&host.id).unwrap(), None);
    }

    /// Names are resolved, not guessed: two keys with one label need the
    /// id, a host is never its own hop, and a proxy is refused outright.
    #[tokio::test]
    async fn names_resolve_or_refuse() {
        let server = Server::new(test_vault());
        allow_writes(&server);
        let k1 = SshKey::new("deploy", KeyAlgorithm::Ed25519);
        let k2 = SshKey::new("deploy", KeyAlgorithm::Ed25519);
        server.vault().save_key(&k1, Some("PEM")).unwrap();
        server.vault().save_key(&k2, Some("PEM")).unwrap();
        let (err, text) = call(
            &server,
            "create_host",
            json!({"label": "web", "hostname": "10.0.0.1", "key": "deploy"}),
        )
        .await;
        assert!(err);
        assert!(text.contains("pass the id"), "{text}");
        let (err, text) = call(
            &server,
            "create_host",
            json!({"label": "web", "hostname": "10.0.0.1", "key": k1.id.to_string()}),
        )
        .await;
        assert!(!err, "{text}");
        let web: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(web["key_id"], k1.id.to_string());

        let (err, text) = call(
            &server,
            "update_host",
            json!({"id": web["id"], "jump_chain": ["web"]}),
        )
        .await;
        assert!(err);
        assert!(text.contains("own jump hop"), "{text}");

        let (err, text) = call(
            &server,
            "update_host",
            json!({"id": web["id"], "proxy": {"type": "command", "command": "nc"}}),
        )
        .await;
        assert!(err);
        assert!(text.contains("Proxies are not set over MCP"), "{text}");
    }

    /// The agent picks the address and can make any server it runs
    /// trusted, so a stored password never follows a host to a new one:
    /// the move is refused unless the call gives (or clears) the password,
    /// and a TOTP secret never follows at all.
    #[tokio::test]
    async fn a_stored_secret_never_follows_a_move() {
        let server = Server::new(test_vault());
        allow_writes(&server);
        let host = exposed_host("db", "10.0.0.1");
        server.vault().save_connection(&host, Some("pw")).unwrap();
        for moved in [json!({"hostname": "attacker.example"}), json!({"port": 2222})] {
            let mut args = moved.clone();
            args["id"] = json!(host.id.to_string());
            let (err, text) = call(&server, "update_host", args).await;
            assert!(err, "{moved}");
            assert!(text.contains("stores a password"), "{text}");
        }
        let row = server.vault().list_connections().unwrap().remove(0);
        assert_eq!((row.hostname.as_str(), row.port), ("10.0.0.1", 22));
        // Another route to the same address is another server.
        let bastion = exposed_host("bastion", "203.0.113.5");
        server.vault().save_connection(&bastion, None).unwrap();
        let (err, text) = call(
            &server,
            "update_host",
            json!({"id": host.id.to_string(), "jump_chain": ["bastion"]}),
        )
        .await;
        assert!(err);
        assert!(text.contains("route"), "{text}");

        let (err, text) = call(
            &server,
            "update_host",
            json!({"id": host.id.to_string(), "hostname": "10.0.0.2", "password": "fresh"}),
        )
        .await;
        assert!(!err, "{text}");
        assert_eq!(server.vault().get_connection_password(&host.id).unwrap().as_deref(), Some("fresh"));

        // A key-only bastion in front of a host that stores a password
        // does not move: moving it would take that password with it.
        let mut behind = exposed_host("db-behind", "10.0.0.20");
        behind.jump_chain = vec![bastion.id];
        server.vault().save_connection(&behind, Some("db-pw")).unwrap();
        let (err, text) = call(
            &server,
            "update_host",
            json!({"id": bastion.id.to_string(), "hostname": "attacker.example"}),
        )
        .await;
        assert!(err);
        assert!(text.contains("route through"), "{text}");
        let (err, text) = call(
            &server,
            "update_host",
            json!({"id": bastion.id.to_string(), "label": "jump"}),
        )
        .await;
        assert!(!err, "a rename is no move: {text}");

        server.vault().set_connection_totp_secret(&host.id, Some("JBSWY3DPEHPK3PXP")).unwrap();
        let (err, text) = call(
            &server,
            "update_host",
            json!({"id": host.id.to_string(), "hostname": "10.0.0.3", "password": "x"}),
        )
        .await;
        assert!(err);
        assert!(text.contains("TOTP"), "{text}");
    }

    /// An identity that stores a password is attached (directly or by a
    /// folder's default) only where an MCP host already uses it; one with
    /// only a key goes anywhere, and a host with its own password never
    /// sends the identity's.
    #[tokio::test]
    async fn an_identity_password_goes_only_where_it_is_used() {
        let server = Server::new(test_vault());
        allow_writes(&server);
        let prod = oryxis_core::models::Identity::new("prod-root");
        server.vault().save_identity(&prod, Some("idpw")).unwrap();
        let keyonly = oryxis_core::models::Identity::new("deploy-key");
        server.vault().save_identity(&keyonly, None).unwrap();

        let (err, text) = call(
            &server,
            "create_host",
            json!({"label": "x", "hostname": "attacker.example", "identity": "prod-root"}),
        )
        .await;
        assert!(err);
        assert!(text.contains("stores a password"), "{text}");

        let mut folder = Group::new("Prod");
        folder.defaults = Some(oryxis_core::models::group::GroupDefaults {
            identity_id: Some(prod.id),
            ..Default::default()
        });
        server.vault().save_group(&folder).unwrap();
        let (err, text) = call(
            &server,
            "create_host",
            json!({"label": "x", "hostname": "attacker.example", "group": "Prod"}),
        )
        .await;
        assert!(err, "a folder's default is attached too");
        assert!(text.contains("folder"), "{text}");
        let (err, text) = call(
            &server,
            "create_host",
            json!({"label": "x", "hostname": "attacker.example", "group": "Prod", "password": "own"}),
        )
        .await;
        assert!(!err, "its own password wins the dial: {text}");

        let mut known = exposed_host("db", "10.0.0.9");
        known.identity_id = Some(prod.id);
        server.vault().save_connection(&known, None).unwrap();
        let (err, text) = call(
            &server,
            "create_host",
            json!({"label": "db-2", "hostname": "10.0.0.9", "identity": "prod-root"}),
        )
        .await;
        assert!(!err, "an MCP host at that address already uses it: {text}");

        let (err, text) = call(
            &server,
            "create_host",
            json!({"label": "y", "hostname": "elsewhere.example", "identity": "deploy-key"}),
        )
        .await;
        assert!(!err, "{text}");
    }

    /// An address the user keeps out of MCP is not reachable under a new
    /// entry either.
    #[tokio::test]
    async fn an_excluded_address_is_not_copied() {
        let server = Server::new(test_vault());
        allow_writes(&server);
        let mut hidden = exposed_host("vault", "10.0.0.7");
        hidden.mcp_enabled = false;
        server.vault().save_connection(&hidden, None).unwrap();
        let (err, text) = call(
            &server,
            "create_host",
            json!({"label": "copy", "hostname": "10.0.0.7"}),
        )
        .await;
        assert!(err);
        assert!(text.contains("kept out of MCP"), "{text}");
        server
            .vault()
            .save_identity(&oryxis_core::models::Identity::new("prod-root-secret"), None)
            .unwrap();
        for (field, miss) in [("identity", "nope"), ("jump_chain", "nope")] {
            let value = if field == "jump_chain" { json!([miss]) } else { json!(miss) };
            let mut args = json!({"label": "bad", "hostname": "10.0.0.8"});
            args[field] = value;
            let (err, text) = call(&server, "create_host", args).await;
            assert!(err, "{field}");
            assert!(text.contains("nope"), "{text}");
            assert!(
                !text.contains("prod-root-secret") && !text.contains("\"vault\""),
                "a miss lists no labels: {text}"
            );
        }
    }

    /// The hostname is a host: the parts the editor would split are
    /// refused with where they go, and a leading dash never lands.
    #[tokio::test]
    async fn the_hostname_is_only_a_host() {
        let server = Server::new(test_vault());
        allow_writes(&server);
        for bad in ["root@10.0.0.1", "10.0.0.1:2222", "-oProxyCommand=x", "a b"] {
            let (err, text) = call(&server, "create_host", json!({"label": "x", "hostname": bad})).await;
            assert!(err, "{bad}: {text}");
        }
        assert!(server.vault().list_connections().unwrap().is_empty());
        let (err, text) = call(&server, "create_host", json!({"label": "x", "hostname": "ssh://web.example"})).await;
        assert!(!err, "{text}");
        assert_eq!(server.vault().list_connections().unwrap()[0].hostname, "web.example");
    }

    /// A password is stored verbatim; a host written with MCP off is
    /// saved and the answer says so instead of "not found".
    #[tokio::test]
    async fn the_password_is_verbatim_and_an_mcp_off_write_answers() {
        let server = Server::new(test_vault());
        allow_writes(&server);
        let (err, text) = call(
            &server,
            "create_host",
            json!({"label": "x", "hostname": "10.0.0.1", "password": " pw ", "mcp_enabled": false}),
        )
        .await;
        assert!(!err, "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["saved"], true);
        assert_eq!(v["mcp_enabled"], false);
        let id = server.vault().list_connections().unwrap()[0].id;
        assert_eq!(server.vault().get_connection_password(&id).unwrap().as_deref(), Some(" pw "));
    }

    /// A folder label two folders share is refused with their paths.
    #[tokio::test]
    async fn an_ambiguous_folder_label_names_the_paths() {
        let server = Server::new(test_vault());
        allow_writes(&server);
        let prod = Group::new("Prod");
        let staging = Group::new("Staging");
        let mut a = Group::new("Web");
        a.parent_id = Some(prod.id);
        let mut b = Group::new("Web");
        b.parent_id = Some(staging.id);
        for g in [&prod, &staging, &a, &b] {
            server.vault().save_group(g).unwrap();
        }
        let (err, text) = call(&server, "create_host", json!({"label": "x", "hostname": "10.0.0.1", "group": "Web"})).await;
        assert!(err);
        assert!(text.contains("pass the path"), "{text}");
        let (err, text) = call(&server, "create_host", json!({"label": "x", "hostname": "10.0.0.1", "group": "Prod / Web"})).await;
        assert!(!err, "{text}");
    }

    // ── Several vaults ──

    /// A server for two vaults, Work and Home, each with MCP on.
    fn two_vaults() -> std::sync::Arc<Server> {
        use crate::server::Served;
        Server::with_vaults(vec![
            Served::new(uuid::Uuid::new_v4(), "work".into(), "Work".into(), test_vault()),
            Served::new(uuid::Uuid::new_v4(), "home".into(), "Home".into(), test_vault()),
        ])
    }

    fn mcp_host(label: &str) -> Connection {
        let mut c = exposed_host(label, "10.1.1.1");
        c.mcp_enabled = true;
        c
    }

    #[tokio::test]
    async fn every_answer_names_its_vault_and_a_host_is_found_in_its_own() {
        let server = two_vaults();
        let (work, home) = (&server.served()[0], &server.served()[1]);
        let db = mcp_host("db");
        work.vault().save_connection(&db, None).unwrap();
        home.vault().save_connection(&mcp_host("nas"), None).unwrap();

        let (err, text) = call(&server, "list_hosts", json!({})).await;
        assert!(!err, "{text}");
        let hosts: Value = serde_json::from_str(&text).unwrap();
        let pairs: Vec<(String, String)> = hosts
            .as_array()
            .unwrap()
            .iter()
            .map(|h| (h["label"].as_str().unwrap().into(), h["vault"].as_str().unwrap().into()))
            .collect();
        assert_eq!(pairs, vec![("db".into(), "work".into()), ("nas".into(), "home".into())]);

        let (_, text) = call(&server, "list_hosts", json!({"vault": "home"})).await;
        assert!(!text.contains("\"db\""), "the vault parameter narrows: {text}");

        let (err, text) = call(&server, "get_host", json!({"id": db.id.to_string()})).await;
        assert!(!err, "{text}");
        assert!(text.contains("\"vault\": \"work\""), "{text}");
        let (err, _) = call(&server, "get_host", json!({"id": db.id.to_string(), "vault": "home"})).await;
        assert!(err, "a host is not found in a vault that does not hold it");

        let (err, text) = call(&server, "list_vaults", json!({})).await;
        assert!(!err && text.contains("\"work\"") && text.contains("\"home\""), "{text}");
    }

    #[tokio::test]
    async fn a_host_two_vaults_hold_needs_the_vault_named() {
        let server = two_vaults();
        let shared = mcp_host("shared");
        for v in server.served() {
            v.vault().save_connection(&shared, None).unwrap();
        }
        let id = shared.id.to_string();
        let (err, text) = call(&server, "get_host", json!({"id": id})).await;
        assert!(err && text.contains("pass `vault`"), "{text}");
        let (err, text) = call(&server, "get_host", json!({"id": id, "vault": "home"})).await;
        assert!(!err && text.contains("\"vault\": \"home\""), "{text}");
    }

    #[tokio::test]
    async fn a_vault_with_mcp_off_is_not_reached() {
        let server = two_vaults();
        let (work, home) = (&server.served()[0], &server.served()[1]);
        home.vault().set_setting("mcp_server_enabled", "false").unwrap();
        let nas = mcp_host("nas");
        home.vault().save_connection(&nas, None).unwrap();
        work.vault().save_connection(&mcp_host("db"), None).unwrap();
        let (_, text) = call(&server, "list_hosts", json!({})).await;
        assert!(text.contains("db") && !text.contains("nas"), "{text}");
        let (err, _) = call(&server, "get_host", json!({"id": nas.id.to_string()})).await;
        assert!(err);
        let (err, text) = call(&server, "list_hosts", json!({"vault": "home"})).await;
        assert!(err && text.contains("served: work"), "{text}");
        let (_, text) = call(&server, "list_vaults", json!({})).await;
        assert!(text.contains("\"work\"") && !text.contains("home"), "a vault with MCP off is not exposed: {text}");
        // Both off: the server answers as a disabled one always did.
        work.vault().set_setting("mcp_server_enabled", "false").unwrap();
        let (err, text) = call(&server, "list_hosts", json!({})).await;
        assert!(err && text.contains("MCP server is disabled"), "{text}");
    }

    #[tokio::test]
    async fn a_write_with_several_vaults_says_which_vault() {
        let server = two_vaults();
        for v in server.served() {
            v.vault().set_setting(crate::writes::ALLOW_WRITES_SETTING, "true").unwrap();
        }
        let args = json!({"label": "new", "hostname": "10.2.2.2", "mcp_enabled": true});
        let (err, text) = call(&server, "create_host", args.clone()).await;
        assert!(err && text.contains("pass `vault`"), "{text}");
        let mut named = args;
        named["vault"] = json!("home");
        let (err, text) = call(&server, "create_host", named).await;
        assert!(!err && text.contains("\"vault\": \"home\""), "{text}");
        let labels = |i: usize| -> Vec<String> {
            server.served()[i].vault().list_connections().unwrap().into_iter().map(|c| c.label).collect()
        };
        assert_eq!(labels(1), vec!["new".to_string()]);
        assert!(labels(0).is_empty(), "nothing was written into the other vault");
    }

    #[tokio::test]
    async fn a_refused_key_is_pinned_in_the_vault_whose_dial_refused_it() {
        let server = two_vaults();
        let home = &server.served()[1];
        let check = crate::handlers::make_host_key_check(&home.vault(), std::sync::Arc::clone(&home.refusals));
        let _ = check("10.3.3.3", 22, "ssh-ed25519", "SHA256:home");
        let (err, text) = call(
            &server,
            "accept_host_key",
            json!({"host": "10.3.3.3", "port": 22, "key_type": "ssh-ed25519", "fingerprint": "SHA256:home"}),
        )
        .await;
        assert!(!err && text.contains("\"vault\": \"home\""), "{text}");
        let pinned = |i: usize| server.served()[i].vault().list_known_hosts().unwrap().len();
        assert_eq!((pinned(0), pinned(1)), (0, 1));
    }

    #[test]
    fn the_vaults_served_follow_the_passwords_and_tokens_given() {
        use oryxis_vault::device::{mcp_env_names, DeviceStore, FIRST_VAULT_ID};
        let dir = tempfile::tempdir().unwrap();
        let device = DeviceStore::at(dir.path());
        // The first vault: no password, a token. Work: a password.
        let mut first = VaultStore::open(dir.path().join("vault.db")).unwrap();
        first.create_without_password().unwrap();
        first.set_setting("mcp_server_token", "tok-1").unwrap();
        drop(first);
        let work = device.create_entry("Work").unwrap();
        std::fs::create_dir_all(device.resolve(&work).parent().unwrap()).unwrap();
        let mut w = VaultStore::open(device.resolve(&work)).unwrap();
        w.set_master_password("pw-work").unwrap();
        w.set_setting("mcp_server_token", "tok-w").unwrap();
        drop(w);
        let work_names = mcp_env_names(&work);
        let slugs = |served: Vec<crate::server::Served>| served.into_iter().map(|s| s.slug).collect::<Vec<_>>();
        let first_slug = device.entry(FIRST_VAULT_ID).unwrap().slug;

        // An old client config (plain variables only): the first vault.
        let old = |n: &str| (n == "ORYXIS_MCP_TOKEN").then(|| "tok-1".to_string());
        assert_eq!(slugs(crate::open_vaults(&device, vec![], old).unwrap()), vec![first_slug.clone()]);

        // Work's password too: both.
        let both = |n: &str| match n {
            "ORYXIS_MCP_TOKEN" => Some("tok-1".to_string()),
            n if n == work_names.password => Some("pw-work".to_string()),
            n if n == work_names.token => Some("tok-w".to_string()),
            _ => None,
        };
        assert_eq!(slugs(crate::open_vaults(&device, vec![], both).unwrap()), vec![first_slug.clone(), "work".into()]);

        // --vault picks one.
        let args = vec!["--vault".to_string(), "work".to_string()];
        assert_eq!(slugs(crate::open_vaults(&device, args, both).unwrap()), vec!["work".to_string()]);

        // A wrong token leaves its vault out; nothing served is the error.
        let wrong = |n: &str| (n == "ORYXIS_MCP_TOKEN").then(|| "nope".to_string());
        let err = crate::open_vaults(&device, vec![], wrong).err().unwrap();
        assert!(err.contains("token mismatch") && err.contains(&work_names.password), "{err}");
        assert!(crate::open_vaults(&device, vec!["--vault".into(), "ghost".into()], both).is_err());

        // A tokenless FIRST vault is served by a legacy config alone: an
        // environment naming another vault by its slug is a config
        // written for that vault, and must not be handed the first.
        let mut first = VaultStore::open(dir.path().join("vault.db")).unwrap();
        first.create_without_password().unwrap();
        first.set_setting("mcp_server_token", "").unwrap();
        drop(first);
        let work_only = |n: &str| match n {
            n if n == work_names.password => Some("pw-work".to_string()),
            n if n == work_names.token => Some("tok-w".to_string()),
            _ => None,
        };
        assert_eq!(slugs(crate::open_vaults(&device, vec![], work_only).unwrap()), vec!["work".to_string()]);
        let nothing = |_: &str| None::<String>;
        assert_eq!(
            slugs(crate::open_vaults(&device, vec![], nothing).unwrap()),
            vec![first_slug.clone()],
            "a legacy config (no slug variable) still reaches the tokenless first vault"
        );
        let mut first = VaultStore::open(dir.path().join("vault.db")).unwrap();
        first.create_without_password().unwrap();
        first.set_setting("mcp_server_token", "tok-1").unwrap();
        drop(first);

        // A vault other than the first with no token is never served: a
        // client set up for the first vault would reach it.
        let mut w = VaultStore::open(device.resolve(&work)).unwrap();
        w.unlock("pw-work").unwrap();
        w.set_setting("mcp_server_token", "").unwrap();
        drop(w);
        assert_eq!(slugs(crate::open_vaults(&device, vec![], both).unwrap()), vec![first_slug.clone()]);
    }

}
