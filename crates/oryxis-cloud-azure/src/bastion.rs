//! Pure-Rust Azure Bastion info lookup and native WebSocket TCP tunnel.
//!
//! Replaces `az network bastion tunnel` with a direct HTTPS `/api/tokens`
//! exchange and `wss://.../webtunnelv2/...` relay over a local TCP port.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::ServerName;
use serde::Deserialize;
use tungstenite::Message;

use oryxis_cloud::CloudError;

use crate::auth::{get_arm_token, http_client};

/// Open a WebSocket over TLS using the workspace `rustls` (`aws-lc-rs`) stack.
fn connect_wss_rustls(
    host: &str,
    ws_url: &str,
) -> Option<tungstenite::WebSocket<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>> {
    let tcp = TcpStream::connect((host, 443)).ok()?;
    let _ = tcp.set_nodelay(true);

    let mut root_store = rustls::RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    let tls_cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .ok()?
    .with_root_certificates(root_store)
    .with_no_client_auth();

    let server_name = ServerName::try_from(host.to_string()).ok()?;
    let conn = rustls::ClientConnection::new(Arc::new(tls_cfg), server_name).ok()?;
    let tls_stream = rustls::StreamOwned::new(conn, tcp);

    let (ws, _) = tungstenite::client(ws_url, tls_stream).ok()?;
    Some(ws)
}

#[derive(Debug, Clone)]
pub struct BastionInfo {
    pub dns_name: String,
    pub sku: String,
}

/// Fetch Bastion host DNS endpoint and SKU via Azure ARM REST API.
pub fn fetch_bastion_info(
    sub_id: &str,
    rg: &str,
    name: &str,
) -> Result<BastionInfo, CloudError> {
    #[derive(Deserialize)]
    struct BastionSkuObj {
        #[serde(default)]
        name: String,
    }
    #[derive(Deserialize)]
    struct BastionProps {
        #[serde(rename = "dnsName", default)]
        dns_name: String,
    }
    #[derive(Deserialize)]
    struct BastionResp {
        #[serde(default)]
        sku: Option<BastionSkuObj>,
        #[serde(default)]
        properties: Option<BastionProps>,
    }

    let client = http_client(10);
    let token = get_arm_token(false, false)?;
    let url = format!(
        "https://management.azure.com/subscriptions/{sub_id}/resourceGroups/{rg}/providers/Microsoft.Network/bastionHosts/{name}?api-version=2023-09-01"
    );

    let resp = client
        .get(&url)
        .bearer_auth(&token)
        .send()
        .and_then(|r| r.error_for_status())
        .or_else(|_| {
            let refreshed = get_arm_token(true, false)?;
            client
                .get(&url)
                .bearer_auth(&refreshed)
                .send()
                .and_then(|r| r.error_for_status())
                .map_err(|e| CloudError::Network(format!("Bastion ARM request failed: {e}")))
        })?;

    let data: BastionResp = resp
        .json()
        .map_err(|e| CloudError::Other(format!("Bastion ARM JSON parse failed: {e}")))?;
    let dns_name = data.properties.map(|p| p.dns_name).unwrap_or_default();
    let sku = data
        .sku
        .map(|s| s.name)
        .unwrap_or_else(|| "Standard".to_string());
    if dns_name.is_empty() {
        return Err(CloudError::InvalidConfig(format!(
            "Bastion '{name}' has no dnsName in ARM response"
        )));
    }
    Ok(BastionInfo { dns_name, sku })
}

/// Bind `127.0.0.1:<local_port>` on an already-bound listener and relay TCP
/// traffic over Azure Bastion WebSocket.
pub fn run_native_bastion_tunnel_on_listener(
    listener: TcpListener,
    bastion: &BastionInfo,
    resource_id: &str,
    hostname: Option<&str>,
    remote_port: u16,
) -> Result<(), CloudError> {
    let ep = bastion.dns_name.clone();
    let sku = bastion.sku.clone();
    let res_id = resource_id.to_string();
    let host_opt = hostname.map(str::to_string);

    for stream in listener.incoming() {
        let mut tcp_client = match stream {
            Ok(s) => s,
            Err(_) => continue,
        };
        let _ = tcp_client.set_nodelay(true);

        let ep = ep.clone();
        let sku = sku.clone();
        let res_id = res_id.clone();
        let host_opt = host_opt.clone();

        std::thread::spawn(move || {
            let client = http_client(15);
            let arm_token = match get_arm_token(false, false) {
                Ok(t) => t,
                Err(_) => return,
            };

            let port_str = remote_port.to_string();
            let mut form_fields: Vec<(&str, &str)> = vec![
                ("resourceId", &res_id),
                ("protocol", "tcptunnel"),
                ("workloadHostPort", &port_str),
                ("aztoken", &arm_token),
            ];
            if let Some(ref h) = host_opt
                && !h.is_empty()
            {
                form_fields.push(("hostname", h));
            }

            #[derive(Deserialize)]
            struct BastionTokenResp {
                #[serde(rename = "authToken")]
                auth_token: String,
                #[serde(rename = "nodeId")]
                node_id: String,
                #[serde(rename = "websocketToken")]
                websocket_token: String,
            }

            let token_url = format!("https://{ep}/api/tokens");
            let resp = match client
                .post(&token_url)
                .form(&form_fields)
                .send()
                .and_then(|r| r.error_for_status())
            {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(
                        target: "oryxis::azure_bastion",
                        bastion = %ep,
                        resource_id = %res_id,
                        error = %e,
                        "Azure Bastion /api/tokens request failed"
                    );
                    return;
                }
            };
            let Ok(tok) = resp.json::<BastionTokenResp>() else {
                tracing::warn!(
                    target: "oryxis::azure_bastion",
                    bastion = %ep,
                    "Azure Bastion /api/tokens JSON parse failed"
                );
                return;
            };

            let ws_url = if sku.eq_ignore_ascii_case("QuickConnect")
                || sku.eq_ignore_ascii_case("Developer")
            {
                format!("wss://{ep}/omni/webtunnel/{}", tok.websocket_token)
            } else {
                format!(
                    "wss://{ep}/webtunnelv2/{}?X-Node-Id={}",
                    tok.websocket_token, tok.node_id
                )
            };

            let Some(mut ws) = connect_wss_rustls(&ep, &ws_url) else {
                tracing::warn!(
                    target: "oryxis::azure_bastion",
                    bastion = %ep,
                    "Azure Bastion WebSocket TLS handshake failed"
                );
                return;
            };

            let _ = tcp_client.set_read_timeout(Some(Duration::from_millis(5)));
            let _ = ws
                .get_mut()
                .get_mut()
                .set_read_timeout(Some(Duration::from_millis(5)));
            let _ = ws.get_mut().get_mut().set_nodelay(true);

            let mut buf = [0u8; 16384];
            loop {
                let mut idle = true;
                match tcp_client.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        idle = false;
                        if ws.send(Message::Binary(buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(ref e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut => {}
                    Err(_) => break,
                }
                match ws.read() {
                    Ok(Message::Binary(data)) => {
                        idle = false;
                        if tcp_client.write_all(&data).is_err() {
                            break;
                        }
                    }
                    Ok(Message::Text(text)) => {
                        idle = false;
                        if tcp_client.write_all(text.as_bytes()).is_err() {
                            break;
                        }
                    }
                    Ok(Message::Ping(p)) => {
                        let _ = ws.send(Message::Pong(p));
                    }
                    Ok(Message::Close(_)) => break,
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(ref e))
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut => {}
                    Err(_) => break,
                }
                if idle {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }

            let _ = ws.close(None);
            let del_url = format!("https://{ep}/api/tokens/{}", tok.auth_token);
            let _ = client
                .delete(&del_url)
                .header("X-Node-Id", &tok.node_id)
                .send();
        });
    }

    Ok(())
}

/// Pick an ephemeral free localhost TCP port for a Bastion WebSocket tunnel.
pub fn find_free_port() -> Result<u16, CloudError> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| CloudError::Network(format!("failed to allocate local port: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| CloudError::Network(format!("failed to read local port: {e}")))?
        .port();
    Ok(port)
}

/// Spawn the Bastion WebSocket tunnel on a detached background thread using a
/// pre-bound ephemeral localhost listener (eliminating bind race conditions)
/// and return the allocated `127.0.0.1:<port>` for SSH clients to connect to.
pub fn spawn_bastion_tunnel_background(
    bastion: BastionInfo,
    resource_id: String,
    hostname: Option<String>,
    remote_port: u16,
) -> Result<u16, CloudError> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| CloudError::Network(format!("failed to allocate local port: {e}")))?;
    let local_port = listener
        .local_addr()
        .map_err(|e| CloudError::Network(format!("failed to read local port: {e}")))?
        .port();
    std::thread::spawn(move || {
        let _ = run_native_bastion_tunnel_on_listener(
            listener,
            &bastion,
            &resource_id,
            hostname.as_deref(),
            remote_port,
        );
    });
    Ok(local_port)
}

static BASTION_NAMES_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<Vec<String>>>> =
    std::sync::OnceLock::new();

/// List available Azure Bastion host names across enabled subscriptions
/// (cached in memory for instant dropdown rendering in the host editor).
pub fn list_bastion_hosts() -> Vec<String> {
    let lock = BASTION_NAMES_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(guard) = lock.lock()
        && let Some(cached) = guard.as_ref()
    {
        return cached.clone();
    }

    #[derive(Deserialize)]
    struct RestSubItem {
        #[serde(rename = "subscriptionId")]
        subscription_id: String,
        #[serde(default)]
        state: String,
    }
    #[derive(Deserialize)]
    struct RestSubResp {
        #[serde(default)]
        value: Vec<RestSubItem>,
    }
    #[derive(Deserialize)]
    struct GraphResp<T> {
        #[serde(default)]
        data: Vec<T>,
    }
    #[derive(Deserialize, Default)]
    struct GraphBastionName {
        name: String,
    }

    let Ok(token) = get_arm_token(false, false) else {
        return Vec::new();
    };
    let client = http_client(10);
    let Ok(sub_resp) = client
        .get("https://management.azure.com/subscriptions?api-version=2020-01-01")
        .bearer_auth(&token)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json::<RestSubResp>())
    else {
        return Vec::new();
    };
    let subs: Vec<String> = sub_resp
        .value
        .into_iter()
        .filter(|s| s.state.eq_ignore_ascii_case("Enabled"))
        .map(|s| s.subscription_id)
        .collect();
    if subs.is_empty() {
        return Vec::new();
    }
    let body = serde_json::json!({
        "subscriptions": subs,
        "query": "Resources | where type =~ 'microsoft.network/bastionhosts' | project name",
    });
    let mut names: Vec<String> = client
        .post("https://management.azure.com/providers/Microsoft.ResourceGraph/resources?api-version=2022-10-01")
        .bearer_auth(&token)
        .json(&body)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.json::<GraphResp<GraphBastionName>>())
        .map(|g| g.data.into_iter().map(|b| b.name).collect())
        .unwrap_or_default();
    names.sort();
    names.dedup();
    if !names.is_empty()
        && let Ok(mut guard) = lock.lock()
    {
        *guard = Some(names.clone());
    }
    names
}

/// Resolve an available Azure Bastion host via ARM REST + Resource Graph,
/// spawn a local WebSocket tunnel for `target_ip_or_host:remote_port`, and
/// return the bound `127.0.0.1:<local_port>`.
///
/// When `preferred_bastion` is `Some(name)`, that Bastion host is selected first.
pub fn resolve_and_spawn_bastion_tunnel(
    target_ip_or_host: &str,
    remote_port: u16,
    preferred_bastion: Option<&str>,
) -> Result<u16, CloudError> {
    #[derive(Deserialize)]
    struct RestSubItem {
        #[serde(rename = "subscriptionId")]
        subscription_id: String,
        #[serde(default)]
        state: String,
    }
    #[derive(Deserialize)]
    struct RestSubResp {
        #[serde(default)]
        value: Vec<RestSubItem>,
    }
    #[derive(Deserialize)]
    struct GraphBastionRow {
        name: String,
        #[serde(rename = "resourceGroup", default)]
        resource_group: String,
        #[serde(rename = "subscriptionId", default)]
        subscription_id: String,
        #[serde(default)]
        location: String,
    }
    #[derive(Deserialize)]
    struct GraphResp<T> {
        data: Vec<T>,
    }
    #[derive(Deserialize)]
    struct GraphNicVmRow {
        #[serde(rename = "vmId", default)]
        vm_id: String,
        #[serde(rename = "privateIp", default)]
        private_ip: String,
    }

    let token = get_arm_token(false, true)?;
    let client = http_client(15);

    let sub_resp: RestSubResp = client
        .get("https://management.azure.com/subscriptions?api-version=2020-01-01")
        .bearer_auth(&token)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| CloudError::Network(format!("ARM subscriptions failed: {e}")))?
        .json()
        .map_err(|e| CloudError::Other(format!("ARM subscriptions parse failed: {e}")))?;

    let subs: Vec<String> = sub_resp
        .value
        .into_iter()
        .filter(|s| s.state.eq_ignore_ascii_case("Enabled"))
        .map(|s| s.subscription_id)
        .collect();
    if subs.is_empty() {
        return Err(CloudError::InvalidConfig(
            "No enabled Azure subscriptions found for Bastion lookup".into(),
        ));
    }

    let body = serde_json::json!({
        "subscriptions": subs,
        "query": "Resources | where type =~ 'microsoft.network/bastionhosts' | project name, resourceGroup, subscriptionId, location",
    });
    let graph: GraphResp<GraphBastionRow> = client
        .post("https://management.azure.com/providers/Microsoft.ResourceGraph/resources?api-version=2022-10-01")
        .bearer_auth(&token)
        .json(&body)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| CloudError::Network(format!("Resource Graph Bastion query failed: {e}")))?
        .json()
        .map_err(|e| CloudError::Other(format!("Resource Graph Bastion parse failed: {e}")))?;

    // Look up the target VM's ARM resourceId by private IP so Bastion
    // `/api/tokens` accepts the tunnel request instead of closing the socket.
    let nic_body = serde_json::json!({
        "subscriptions": subs,
        "query": format!(
            "Resources | where type =~ 'microsoft.network/networkinterfaces' | where isnotnull(properties.virtualMachine.id) | project vmId=tostring(properties.virtualMachine.id), privateIp=tostring(properties.ipConfigurations[0].properties.privateIPAddress) | where privateIp == '{}'",
            target_ip_or_host.replace('\'', "")
        ),
    });
    let mut resource_id = client
        .post("https://management.azure.com/providers/Microsoft.ResourceGraph/resources?api-version=2022-10-01")
        .bearer_auth(&token)
        .json(&nic_body)
        .send()
        .and_then(|r| r.error_for_status())
        .ok()
        .and_then(|r| r.json::<GraphResp<GraphNicVmRow>>().ok())
        .and_then(|g| g.data.into_iter().find(|n| !n.private_ip.is_empty()).map(|n| n.vm_id))
        .unwrap_or_default();

    // If not found in standalone VM NICs, search VMSS NICs to get the exact
    // VMSS instance resourceId (`.../virtualMachineScaleSets/{name}/virtualMachines/{idx}`).
    if resource_id.is_empty() {
        #[derive(Deserialize)]
        struct GraphVmssRow {
            name: String,
            #[serde(rename = "resourceGroup", default)]
            resource_group: String,
            #[serde(rename = "subscriptionId", default)]
            subscription_id: String,
        }
        #[derive(Deserialize)]
        struct RestVmssNicResp {
            #[serde(default)]
            value: Vec<RestVmssNicItem>,
        }
        #[derive(Deserialize)]
        struct RestVmssNicItem {
            #[serde(default)]
            properties: Option<RestVmssNicProps>,
        }
        #[derive(Deserialize)]
        struct RestVmssNicProps {
            #[serde(rename = "virtualMachine", default)]
            virtual_machine: Option<RestIdRef>,
            #[serde(rename = "ipConfigurations", default)]
            ip_configurations: Vec<RestVmssIpCfg>,
        }
        #[derive(Deserialize)]
        struct RestIdRef {
            #[serde(default)]
            id: String,
        }
        #[derive(Deserialize)]
        struct RestVmssIpCfg {
            #[serde(default)]
            properties: Option<RestVmssIpProps>,
        }
        #[derive(Deserialize)]
        struct RestVmssIpProps {
            #[serde(rename = "privateIPAddress")]
            private_ip_address: Option<String>,
        }

        let vmss_body = serde_json::json!({
            "subscriptions": subs,
            "query": "Resources | where type =~ 'microsoft.compute/virtualmachinescalesets' | project name, resourceGroup, subscriptionId",
        });
        if let Ok(resp) = client
            .post("https://management.azure.com/providers/Microsoft.ResourceGraph/resources?api-version=2022-10-01")
            .bearer_auth(&token)
            .json(&vmss_body)
            .send()
            .and_then(|r| r.error_for_status())
            && let Ok(vmss_graph) = resp.json::<GraphResp<GraphVmssRow>>()
        {
            'outer: for ss in vmss_graph.data {
                let url = format!(
                    "https://management.azure.com/subscriptions/{}/resourceGroups/{}/providers/Microsoft.Compute/virtualMachineScaleSets/{}/networkInterfaces?api-version=2023-09-01",
                    ss.subscription_id, ss.resource_group, ss.name
                );
                if let Ok(nr) = client
                    .get(&url)
                    .bearer_auth(&token)
                    .send()
                    .and_then(|r| r.error_for_status())
                    && let Ok(nd) = nr.json::<RestVmssNicResp>()
                {
                    for nic in nd.value {
                        if let Some(props) = nic.properties {
                            let vm_ref_id = props
                                .virtual_machine
                                .map(|r| r.id)
                                .unwrap_or_default();
                            for ipc in props.ip_configurations {
                                if let Some(ipp) = ipc.properties
                                    && ipp.private_ip_address.as_deref() == Some(target_ip_or_host)
                                    && !vm_ref_id.is_empty()
                                {
                                    resource_id = vm_ref_id;
                                    break 'outer;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Prefer a Bastion host in the same subscription and region/resource-group
    // family as the target VM/VMSS resourceId.
    let target_sub = resource_id
        .split('/')
        .nth(2)
        .unwrap_or("")
        .to_lowercase();
    let target_rg = resource_id
        .split('/')
        .nth(4)
        .unwrap_or("")
        .to_lowercase();
    let target_prefix = target_rg
        .strip_prefix("rg-")
        .and_then(|s| s.split('-').next())
        .unwrap_or("")
        .to_string();

    let preferred = preferred_bastion
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let chosen = preferred
        .and_then(|want| {
            graph
                .data
                .iter()
                .find(|b| b.name.eq_ignore_ascii_case(want))
        })
        .or_else(|| {
            graph.data.iter().find(|b| {
                !target_sub.is_empty()
                    && b.subscription_id.eq_ignore_ascii_case(&target_sub)
                    && !target_prefix.is_empty()
                    && (b.name.to_lowercase().contains(&target_prefix)
                        || b.resource_group.to_lowercase().contains(&target_prefix))
            })
        })
        .or_else(|| {
            graph
                .data
                .iter()
                .find(|b| !target_sub.is_empty() && b.subscription_id.eq_ignore_ascii_case(&target_sub))
        })
        .or_else(|| {
            graph.data.iter().find(|b| {
                !target_prefix.is_empty()
                    && (b.name.to_lowercase().contains(&target_prefix)
                        || b.resource_group.to_lowercase().contains(&target_prefix))
            })
        })
        .or_else(|| graph.data.iter().find(|b| b.name.to_lowercase().contains("hub")))
        .or_else(|| graph.data.first())
        .ok_or_else(|| {
            CloudError::InvalidConfig("No Azure Bastion host found in enabled subscriptions".into())
        })?;
    let _ = &chosen.location;

    // For VMSS instances (whose NICs don't appear in `properties.virtualMachine.id`),
    // Azure Bastion IP-based tcptunnel accepts the Bastion host's own ARM resourceId.
    let effective_resource_id = if resource_id.is_empty() {
        format!(
            "/subscriptions/{}/resourceGroups/{}/providers/Microsoft.Network/bastionHosts/{}",
            chosen.subscription_id, chosen.resource_group, chosen.name
        )
    } else {
        resource_id.clone()
    };

    let bastion = fetch_bastion_info(&chosen.subscription_id, &chosen.resource_group, &chosen.name)?;
    tracing::info!(
        target: "oryxis::azure_bastion",
        target = %target_ip_or_host,
        bastion_name = %chosen.name,
        bastion_rg = %chosen.resource_group,
        bastion_sub = %chosen.subscription_id,
        bastion_dns = %bastion.dns_name,
        resource_id = %effective_resource_id,
        "Resolved Azure Bastion host for tunnel"
    );
    let hostname_opt = if resource_id.is_empty() {
        Some(target_ip_or_host.to_string())
    } else {
        None
    };
    spawn_bastion_tunnel_background(bastion, effective_resource_id, hostname_opt, remote_port)
}
