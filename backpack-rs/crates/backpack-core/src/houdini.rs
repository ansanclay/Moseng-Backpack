//! Houdini bridge — send materials/textures to a running "Backpack for
//! Houdini" session. Port of `backpack/ui/houdini_bridge.py`.
//!
//! Wire protocol: 4-byte big-endian length prefix + UTF-8 JSON body; the
//! server answers with one frame of the same shape.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::{Value, json};

use crate::scanner::{ScannedAsset, ScannedMaterial};

pub const HOST: [u8; 4] = [127, 0, 0, 1];
pub const PORT: u16 = 29700;
/// How long to wait for the server's answer.
pub const TIMEOUT: Duration = Duration::from_secs(4);
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

pub fn address() -> SocketAddr {
    SocketAddr::from((HOST, PORT))
}

/// Quick probe: is Backpack for Houdini listening? (blocks ≤ 0.5 s)
pub fn is_available() -> bool {
    is_available_at(address())
}

pub fn is_available_at(addr: SocketAddr) -> bool {
    TcpStream::connect_timeout(&addr, PROBE_TIMEOUT).is_ok()
}

/// `Path.resolve()`: absolute, symlinks resolved, without Windows' `\\?\`.
pub fn resolved(path: &Path) -> String {
    let p = std::fs::canonicalize(path).unwrap_or_else(|_| std::path::absolute(path).unwrap_or(path.to_path_buf()));
    let s = p.to_string_lossy().into_owned();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s
    }
}

fn recv_exact(stream: &mut TcpStream, n: usize) -> Option<Vec<u8>> {
    let mut buf = vec![0; n];
    stream.read_exact(&mut buf).ok()?;
    Some(buf)
}

/// One length-prefixed JSON frame, or None on any error.
fn recv_frame(stream: &mut TcpStream) -> Option<Value> {
    let header = recv_exact(stream, 4)?;
    let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
    let body = recv_exact(stream, len)?;
    serde_json::from_slice(&body).ok()
}

/// Send one payload to `addr` and return the server's answer
/// (`{"status": "sent"}` if it closed without one).
pub fn send_to(addr: SocketAddr, payload: &Value) -> io::Result<Value> {
    let body = serde_json::to_vec(payload).map_err(io::Error::other)?;
    let len = u32::try_from(body.len()).map_err(|_| io::Error::other("payload too large"))?;
    let mut stream = TcpStream::connect_timeout(&addr, TIMEOUT)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let mut frame = len.to_be_bytes().to_vec();
    frame.extend_from_slice(&body);
    stream.write_all(&frame)?;
    Ok(recv_frame(&mut stream).filter(|v| !v.is_null()).unwrap_or_else(|| json!({"status": "sent"})))
}

/// `import_material`: build a full RS material network in /mat.
pub fn material_payload(name: &str, maps: &IndexMap<String, String>, preview: &str) -> Value {
    json!({"version": 1, "action": "import_material", "name": name, "maps": maps, "preview": preview})
}

/// `send_image`: add one texture node to the active RS Material Builder.
pub fn image_payload(abs_path: &str, sub_type: &str, name: &str) -> Value {
    json!({
        "version": 1,
        "action": "send_image",
        "path": abs_path,
        "sub_type": sub_type,
        "name": if name.is_empty() { abs_path } else { name },
    })
}

/// Payload for a scanned material: first map per sub-type (untyped maps
/// count as albedo), resolved paths, preview if it exists.
pub fn material_from_scan(mat: &ScannedMaterial) -> Value {
    let mut maps = IndexMap::new();
    for a in &mat.maps {
        let st = if a.sub_type.is_empty() { "albedo" } else { &a.sub_type };
        maps.entry(st.to_string()).or_insert_with(|| resolved(&a.path));
    }
    let preview = mat.preview_path.as_deref().filter(|p| p.exists()).map(resolved).unwrap_or_default();
    material_payload(&mat.name, &maps, &preview)
}

/// Payload for a single texture.
pub fn image_from_scan(asset: &ScannedAsset) -> Value {
    let st = if asset.sub_type.is_empty() { "albedo" } else { &asset.sub_type };
    image_payload(&resolved(&asset.path), st, &asset.filename)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn serve_once(reply: Option<Value>) -> (SocketAddr, std::thread::JoinHandle<Value>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let req = recv_frame(&mut s).unwrap();
            if let Some(reply) = reply {
                let body = serde_json::to_vec(&reply).unwrap();
                s.write_all(&(body.len() as u32).to_be_bytes()).unwrap();
                s.write_all(&body).unwrap();
            }
            req
        });
        (addr, handle)
    }

    #[test]
    fn frames_round_trip() {
        let (addr, server) = serve_once(Some(json!({"status": "received", "node": "Rock_Mossy"})));
        let mut maps = IndexMap::new();
        maps.insert("albedo".to_string(), "D:/a.png".to_string());
        let reply = send_to(addr, &material_payload("Rock_Mossy", &maps, "")).unwrap();
        assert_eq!(reply["node"], "Rock_Mossy");
        let req = server.join().unwrap();
        assert_eq!(req["action"], "import_material");
        assert_eq!(req["version"], 1);
        assert_eq!(req["maps"]["albedo"], "D:/a.png");
    }

    #[test]
    fn missing_reply_means_sent() {
        let (addr, server) = serve_once(None);
        let reply = send_to(addr, &image_payload("D:/n.png", "normal", "n.png")).unwrap();
        assert_eq!(reply, json!({"status": "sent"}));
        assert_eq!(server.join().unwrap()["sub_type"], "normal");
    }

    #[test]
    fn closed_port_is_unavailable() {
        let addr = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap(); // listener dropped
        assert!(!is_available_at(addr));
        assert!(send_to(addr, &json!({})).is_err());
    }
}
