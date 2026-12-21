//! QUIC relay for natsu-host (Natsu Mesh, #190). It terminates the phone
//! protocol with the host's link identity and forwards every authenticated
//! frame, tagged with the peer's certificate fingerprint, to the host's
//! loopback `/mobile` route. Pairing, devices and transcripts live in the host.
//!
//! `natsu-host-link identity` prints a fresh identity as JSON.
//! `natsu-host-link serve` reads `{identity, listen, upstream, secret}` as one
//! JSON line from stdin and runs until stdin closes.
//! `natsu-host-link probe <natsu://pair link> [--watch <seconds>]` pairs like a
//! phone, reads the workspace and its newest conversation, then unpairs: a
//! check that a phone on this network could connect.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use natsu_mobile_link::{
    exchange, serve, server_endpoint, Address, Gate, Identity, LinkResult, WatchSink, VERSION,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashMap, io::BufRead, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

#[derive(Deserialize)]
struct Config {
    identity: Identity,
    listen: String,
    upstream: u16,
    secret: String,
}

/// The host's loopback route. One HTTP/1.1 request per call, as the host's
/// server closes idle sockets on its own schedule.
struct Upstream {
    port: u16,
    secret: String,
}
impl Upstream {
    async fn call(&self, body: Value, wait: Duration) -> LinkResult<Value> {
        let body = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
        let exchange = async {
            let mut stream = TcpStream::connect(("127.0.0.1", self.port))
                .await
                .map_err(|_| "Host is unavailable".to_string())?;
            let head = format!(
                "POST /mobile HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                self.secret,
                body.len()
            );
            stream
                .write_all(head.as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            stream.write_all(&body).await.map_err(|e| e.to_string())?;
            let mut response = Vec::new();
            stream
                .read_to_end(&mut response)
                .await
                .map_err(|e| e.to_string())?;
            Ok::<_, String>(response)
        };
        let response = timeout(wait, exchange)
            .await
            .map_err(|_| "Host did not answer".to_string())??;
        let value = parse_response(&response)?;
        match value.get("error").and_then(Value::as_str) {
            Some(error) => Err(error.into()),
            None => Ok(value.get("result").cloned().unwrap_or(Value::Null)),
        }
    }
}

/// The JSON body of an HTTP/1.1 response, plain or chunked.
fn parse_response(response: &[u8]) -> LinkResult<Value> {
    let split = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("Invalid host response")?;
    let head = String::from_utf8_lossy(&response[..split]).to_ascii_lowercase();
    let mut body = response[split + 4..].to_vec();
    if head.contains("transfer-encoding: chunked") {
        let mut plain = Vec::new();
        let mut rest = body.as_slice();
        loop {
            let line = rest
                .windows(2)
                .position(|w| w == b"\r\n")
                .ok_or("Invalid host response")?;
            let size = usize::from_str_radix(
                String::from_utf8_lossy(&rest[..line])
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim(),
                16,
            )
            .map_err(|_| "Invalid host response")?;
            rest = &rest[line + 2..];
            if size == 0 {
                break;
            }
            if rest.len() < size + 2 {
                return Err("Invalid host response".into());
            }
            plain.extend_from_slice(&rest[..size]);
            rest = &rest[size + 2..];
        }
        body = plain;
    }
    serde_json::from_slice(&body).map_err(|_| "Invalid host response".into())
}

/// Replaces the TLS gate with the host's current list, so revocations and
/// new invitations reach the handshake within a second.
async fn refresh_gate(upstream: &Upstream, gate: &Gate) {
    let Ok(entries) = upstream
        .call(json!({"op": "gate"}), Duration::from_secs(5))
        .await
    else {
        return;
    };
    let mut next = HashMap::new();
    for entry in entries.as_array().into_iter().flatten() {
        if let Some(key) = entry["fingerprint"].as_str() {
            next.insert(key.to_string(), entry["expires"].as_u64());
        }
    }
    *gate.0.write().unwrap() = next;
}

async fn watch(
    upstream: Arc<Upstream>,
    peer: String,
    request: Value,
    sink: WatchSink,
) -> LinkResult<()> {
    let opened = upstream
        .call(
            json!({"op": "watch", "peer": peer, "request": request}),
            Duration::from_secs(20),
        )
        .await?;
    let id = opened["watchId"]
        .as_str()
        .ok_or("Invalid host response")?
        .to_string();
    tokio::spawn(async move {
        loop {
            let next = tokio::select! {
                next = upstream.call(json!({"op": "next", "watchId": id, "waitMs": 10_000}), Duration::from_secs(19)) => next,
                _ = sink.closed() => break,
            };
            let Ok(next) = next else {
                let _ = sink.send(json!({"error": "Host is unavailable"})).await;
                break;
            };
            for frame in next["frames"].as_array().into_iter().flatten() {
                if sink.send(frame.clone()).await.is_err() {
                    break;
                }
            }
            if !next["end"].is_null() || sink.is_closed() {
                break;
            }
        }
        let _ = upstream
            .call(
                json!({"op": "close", "watchId": id}),
                Duration::from_secs(5),
            )
            .await;
    });
    Ok(())
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let result = match mode.as_str() {
        "identity" => Identity::generate().and_then(|identity| {
            println!(
                "{}",
                serde_json::to_string(&identity).map_err(|e| e.to_string())?
            );
            Ok(())
        }),
        "serve" => run(),
        "probe" => probe(),
        "--version" => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => Err("Use: natsu-host-link identity | serve | probe <link>".into()),
    };
    if let Err(error) = result {
        eprintln!("natsu-host-link: {error}");
        std::process::exit(1);
    }
}

fn run() -> LinkResult<()> {
    let stdin = std::io::stdin();
    let mut line = String::new();
    stdin
        .lock()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let config: Config = serde_json::from_str(&line).map_err(|_| "Invalid relay configuration")?;
    let listen: SocketAddr = config
        .listen
        .parse()
        .map_err(|_| "Invalid listen address")?;
    // The host holds stdin open; when it goes, so does the relay.
    std::thread::spawn(move || {
        let mut rest = Vec::new();
        let _ = std::io::Read::read_to_end(&mut std::io::stdin(), &mut rest);
        std::process::exit(0);
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async move {
        let upstream = Arc::new(Upstream {
            port: config.upstream,
            secret: config.secret,
        });
        let gate = Gate::default();
        refresh_gate(&upstream, &gate).await;
        let endpoint = server_endpoint(&config.identity, gate.clone(), listen)?;
        {
            let (upstream, gate) = (upstream.clone(), gate.clone());
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    refresh_gate(&upstream, &gate).await;
                }
            });
        }
        let handler = {
            let (upstream, gate) = (upstream.clone(), gate.clone());
            move |peer: String, request: Value| {
                let (upstream, gate) = (upstream.clone(), gate.clone());
                async move {
                    let pairing = matches!(
                        request["method"].as_str(),
                        Some("device.enroll" | "device.leave")
                    );
                    let result = upstream
                        .call(
                            json!({"op": "request", "peer": peer, "request": request}),
                            Duration::from_secs(25),
                        )
                        .await;
                    // The phone's next connection uses its new identity: admit it now.
                    if pairing {
                        refresh_gate(&upstream, &gate).await;
                    }
                    result
                }
            }
        };
        let watcher = move |peer: String, request: Value, sink: WatchSink| {
            watch(upstream.clone(), peer, request, sink)
        };
        serve(endpoint, gate, handler, watcher).await;
        Ok(())
    })
}

#[derive(Deserialize)]
struct Invitation {
    fingerprint: String,
    addresses: Vec<Address>,
    identity: Identity,
}

fn probe() -> LinkResult<()> {
    let args: Vec<String> = std::env::args().collect();
    let link = args.get(2).ok_or("Give the natsu://pair link")?;
    let watch_for = args
        .iter()
        .position(|a| a == "--watch")
        .and_then(|i| args.get(i + 1))
        .map(|v| v.parse::<u64>().map_err(|_| "Invalid --watch seconds"))
        .transpose()?;
    let code = link
        .trim()
        .strip_prefix("natsu://pair?i=")
        .ok_or("Not a natsu://pair link")?;
    let invitation: Invitation = serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(code)
            .map_err(|_| "Invalid pairing link")?,
    )
    .map_err(|_| "Invalid pairing link")?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async move {
        let device = Identity::generate()?;
        let join = invitation.identity.fingerprint()?;
        let request = |method: &str, params: Value| {
            json!({"version": VERSION, "id": format!("probe-{method}"), "method": method, "params": params})
        };
        let enrolled = exchange(
            &invitation.identity,
            &invitation.fingerprint,
            &invitation.addresses,
            request(
                "device.enroll",
                json!({"certificate": device.certificate, "proof": device.proof(&join)?, "name": "natsu-host-link probe"}),
            ),
        )
        .await?;
        println!("paired: {enrolled}");
        let pin = invitation.fingerprint.clone();
        let call = |method: &'static str, params: Value| {
            let (device, pin, addresses) = (&device, &pin, &invitation.addresses);
            async move { exchange(device, pin, addresses, request(method, params)).await }
        };
        let result = async {
            let workspace = call("workspace.list", json!({})).await?;
            println!(
                "workspace: {} projects, {} sessions",
                workspace["projects"].as_array().map_or(0, Vec::len),
                workspace["sessions"].as_array().map_or(0, Vec::len)
            );
            if let Some(session) = workspace["sessions"][0]["id"].as_str() {
                let read = call("conversation.read", json!({"conversationId": session})).await?;
                println!(
                    "read {session}: {} turns, busy {}",
                    read["turns"].as_array().map_or(0, Vec::len),
                    read["busy"]
                );
                if let Some(seconds) = watch_for {
                    let watch = natsu_mobile_link::watch(
                        &device,
                        &pin,
                        &invitation.addresses,
                        request("conversation.watch", json!({"conversationId": session, "tail": 3, "incremental": true})),
                    )
                    .await?;
                    let until = tokio::time::Instant::now() + Duration::from_secs(seconds);
                    while tokio::time::Instant::now() < until {
                        for frame in watch.next(Duration::from_secs(1)).await? {
                            let text = frame.to_string();
                            println!("frame: {}", &text[..text.len().min(300)]);
                        }
                    }
                    watch.close().await;
                }
            }
            Ok::<_, String>(())
        }
        .await;
        let left = call("device.leave", json!({})).await;
        println!("unpaired: {}", left.is_ok());
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_plain_and_chunked_host_responses() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\n\r\n{\"result\":1}\n";
        assert_eq!(parse_response(plain).unwrap()["result"], 1);
        let chunked =
            b"HTTP/1.1 400 Bad\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{\"err\r\n8\r\nor\":\"x\"}\r\n0\r\n\r\n";
        assert_eq!(parse_response(chunked).unwrap()["error"], "x");
        assert!(parse_response(b"garbage").is_err());
    }
}
