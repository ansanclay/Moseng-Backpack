//! Houdini bridge — send materials/textures to a running "Backpack for
//! Houdini" session. Port of `backpack/ui/houdini_bridge.py`.
//!
//! Moseng's Hassan for Blender speaks the same protocol on its own port
//! (`BLENDER_PORT`), so both can run at once; it ignores the Houdini-only
//! fields (`context`, `renderer`, `library`).
//!
//! Wire protocol: 4-byte big-endian length prefix + UTF-8 JSON body; the
//! server answers with one frame of the same shape.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::{Value, json};

use crate::plant;
use crate::scanner::{ScannedAsset, ScannedMaterial};

pub const HOST: [u8; 4] = [127, 0, 0, 1];
pub const PORT: u16 = 29700;
/// Moseng's Hassan for Blender.
pub const BLENDER_PORT: u16 = 29701;
/// How long to wait for the server's answer.
pub const TIMEOUT: Duration = Duration::from_secs(4);
const PROBE_TIMEOUT: Duration = Duration::from_millis(500);

pub fn address() -> SocketAddr {
    SocketAddr::from((HOST, PORT))
}

pub fn blender_address() -> SocketAddr {
    SocketAddr::from((HOST, BLENDER_PORT))
}

/// Quick probe: is Moseng's Hassan listening? (blocks ≤ 0.5 s)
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

// ── Protocol 2: the pipeline ────────────────────────────────────────────────

/// Where things go in Houdini: `/obj` (and `/mat`), or Solaris `/stage`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Context {
    #[default]
    Obj,
    Stage,
}

impl Context {
    pub fn as_str(self) -> &'static str {
        match self {
            Context::Obj => "obj",
            Context::Stage => "stage",
        }
    }
}

/// Which renderer a Solaris material is built for (in the Material Library
/// LOP the user has active).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Renderer {
    #[default]
    Redshift,
    /// Karma Material Builder (MaterialX standard surface).
    Karma,
    /// Plain MaterialX Builder.
    MaterialX,
    /// Arnold Material Builder (standard_surface).
    Arnold,
    /// USD MaterialX Builder (Arnold), as HtoA's tool makes it.
    ArnoldMaterialX,
}

impl Renderer {
    pub const ALL: [Renderer; 5] =
        [Renderer::Redshift, Renderer::Karma, Renderer::MaterialX, Renderer::Arnold, Renderer::ArnoldMaterialX];

    pub fn as_str(self) -> &'static str {
        match self {
            Renderer::Redshift => "redshift",
            Renderer::Karma => "karma",
            Renderer::MaterialX => "mtlx",
            Renderer::Arnold => "arnold",
            Renderer::ArnoldMaterialX => "arnold_mtlx",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Renderer::Redshift => "Redshift",
            Renderer::Karma => "Karma",
            Renderer::MaterialX => "MaterialX",
            Renderer::Arnold => "Arnold",
            Renderer::ArnoldMaterialX => "Arnold MtlX",
        }
    }
}

/// What a running Houdini or Blender told `ping` (protocol 2; older
/// plugins only say "pong", which leaves these empty).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    pub protocol: u32,
    /// `houdini` or `blender`.
    pub app: String,
    /// The open scene file (`untitled.hip` when none was saved; empty in a
    /// Blender that never saved).
    pub hip: String,
    /// The application's version.
    pub version: String,
    pub unsaved: bool,
}

impl Session {
    pub fn from_reply(v: &Value) -> Self {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        Self {
            protocol: v.get("protocol").and_then(Value::as_u64).unwrap_or(1) as u32,
            app: v.get("app").and_then(Value::as_str).unwrap_or("houdini").to_string(),
            hip: s("hip"),
            version: if v.get("blender").is_some() { s("blender") } else { s("houdini") },
            unsaved: v.get("unsaved").and_then(Value::as_bool).unwrap_or(false),
        }
    }

    /// A scene that was saved somewhere (not the default untitled one).
    pub fn has_file(&self) -> bool {
        !self.hip.is_empty() && !self.hip.to_lowercase().ends_with("untitled.hip")
    }
}

/// Ask what is open. `Err` when nothing listens; `Ok(None)` when Houdini is
/// there but busy (no answer within `timeout`).
pub fn ping_at(addr: SocketAddr, timeout: Duration) -> io::Result<Option<Session>> {
    let body = serde_json::to_vec(&json!({"version": 2, "action": "ping"})).map_err(io::Error::other)?;
    let mut stream = TcpStream::connect_timeout(&addr, PROBE_TIMEOUT)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let mut frame = (body.len() as u32).to_be_bytes().to_vec();
    frame.extend_from_slice(&body);
    stream.write_all(&frame)?;
    Ok(recv_frame(&mut stream).map(|v| Session::from_reply(&v)))
}

/// `save_scene`: save the open scene as `path` (a new version; Houdini
/// refuses to overwrite).
pub fn save_scene_payload(path: &str) -> Value {
    json!({"version": 2, "action": "save_scene", "path": path})
}

/// `open_scene`: open a scene file.
pub fn open_scene_payload(path: &str) -> Value {
    json!({"version": 2, "action": "open_scene", "path": path})
}

/// `import_cache`: bring a cache in (`path` with `$F4` for sequences).
pub fn import_cache_payload(path: &str, name: &str, kind: &str, context: Context) -> Value {
    json!({"version": 2, "action": "import_cache", "path": path, "name": name, "kind": kind, "context": context.as_str()})
}

/// A material payload aimed at `/mat`, or at the active Solaris Material
/// Library (built for `renderer`).
pub fn with_context(mut payload: Value, context: Context, renderer: Renderer) -> Value {
    if context == Context::Stage
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("version".into(), json!(2));
        obj.insert("context".into(), json!("stage"));
        obj.insert("renderer".into(), json!(renderer.as_str()));
    }
    payload
}

/// Tell Houdini where the library is: it links paths inside it through
/// `$BACKPACK` (a scene variable saved with the hip file).
pub fn with_library(mut payload: Value, library: Option<&Path>) -> Value {
    if let (Some(root), Some(obj)) = (library, payload.as_object_mut()) {
        obj.insert("library".into(), json!(houdini_path(root)));
    }
    payload
}

/// Houdini paths use forward slashes.
pub fn houdini_path(path: &Path) -> String {
    resolved(path).replace('\\', "/")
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

/// `import_plant`: a Quixel 3D plant as a Solaris component — every
/// variation at `lod` (changeable in Houdini), its Atlas material and, for
/// the last LOD when there is one, the Billboard material. `None` when the
/// asset is not a plant.
pub fn plant_payload(mat: &ScannedMaterial, lod: u32, renderer: Renderer) -> Option<Value> {
    let vars = plant::variations(mat);
    let max = plant::max_lod(&vars)?;
    let maps = |set: &str| -> IndexMap<String, String> {
        plant::textures(&mat.path, set).into_iter().map(|(k, p)| (k, houdini_path(&p))).collect()
    };
    let billboard = maps("Billboard");
    let billboard_lod = (!billboard.is_empty() && max > 0).then_some(max);
    let variations: Vec<Value> = vars
        .iter()
        .filter_map(|v| {
            let dir = v.template.parent()?;
            let file = v.template.file_name()?.to_string_lossy().into_owned();
            Some(json!({"name": v.name, "template": format!("{}/{file}", houdini_path(dir)), "lods": v.lods}))
        })
        .collect();
    Some(json!({
        "version": 2,
        "action": "import_plant",
        "name": plant::quixel_name(&mat.path).unwrap_or_else(|| mat.name.clone()),
        "lod": lod.min(max),
        "max_lod": max,
        "billboard_lod": billboard_lod,
        "variations": variations,
        "maps": maps("Atlas"),
        "billboard": billboard,
        "renderer": renderer.as_str(),
    }))
}

/// `import_asset`: 3D asset folders (see `plant::asset_lods`) as one Hassan
/// Asset LOP in Solaris, each a variation at `lod`, with a Point Instancer —
/// or added to the Hassan Asset selected in Houdini. Reads the Quixel JSON
/// for the name, so only when sending.
pub fn asset_payload(mats: &[&ScannedMaterial], lod: u32, renderer: Renderer) -> Value {
    let name = match mats {
        [one] => plant::quixel_name(&one.path).unwrap_or_else(|| one.name.clone()),
        _ => "assets".into(),
    };
    let folders: Vec<String> = mats.iter().map(|m| houdini_path(&m.path)).collect();
    json!({
        "version": 2,
        "action": "import_asset",
        "name": name,
        "folders": folders,
        "lod": lod,
        "renderer": renderer.as_str(),
    })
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
    fn pipeline_payloads_and_ping() {
        let (addr, server) = serve_once(Some(json!({
            "status": "pong", "protocol": 2, "hip": "J:/P/work/Base/0001/hip/P_Base_v003.hip",
            "houdini": "20.5.684", "unsaved": true
        })));
        let s = ping_at(addr, Duration::from_secs(2)).unwrap().unwrap();
        assert_eq!((s.protocol, s.version.as_str(), s.unsaved, s.has_file()), (2, "20.5.684", true, true));
        assert_eq!(s.app, "houdini");
        assert_eq!(server.join().unwrap()["action"], "ping");
        // An old plugin: only "pong".
        let old = Session::from_reply(&json!({"status": "pong"}));
        assert_eq!((old.protocol, old.has_file()), (1, false));
        // Moseng's Hassan for Blender: an unsaved scene has no path.
        let b = Session::from_reply(&json!({
            "status": "pong", "protocol": 2, "app": "blender", "hip": "", "blender": "4.5.3", "unsaved": true
        }));
        assert_eq!((b.app.as_str(), b.version.as_str(), b.has_file()), ("blender", "4.5.3", false));
        let b = Session::from_reply(&json!({"app": "blender", "hip": "D:/P/Shot_01_v002.blend", "blender": "4.5.3"}));
        assert!(b.has_file());

        let p = import_cache_payload("D:/c/fire.$F4.bgeo.sc", "fire", "bgeo.sc", Context::Stage);
        assert_eq!((p["action"].as_str(), p["context"].as_str()), (Some("import_cache"), Some("stage")));
        let m = with_context(material_payload("Rock", &IndexMap::new(), ""), Context::Stage, Renderer::Karma);
        assert_eq!((m["context"].as_str(), m["version"].as_u64()), (Some("stage"), Some(2)));
        assert_eq!(m["renderer"].as_str(), Some("karma"));
        let m = with_context(material_payload("Rock", &IndexMap::new(), ""), Context::Obj, Renderer::Karma);
        assert!(m.get("context").is_none() && m.get("renderer").is_none());
        let (lib, want) =
            if cfg!(windows) { (r"M:\BACKPACK", "M:/BACKPACK") } else { ("/mnt/M/BACKPACK", "/mnt/M/BACKPACK") };
        let m = with_library(material_payload("Rock", &IndexMap::new(), ""), Some(Path::new(lib)));
        assert_eq!(m["library"].as_str(), Some(want));
        assert!(with_library(m.clone(), None)["library"] == m["library"]);
        assert_eq!(save_scene_payload("D:/a.hip")["action"], "save_scene");
    }

    #[test]
    fn asset_payload_lists_the_folders() {
        let dir = tempfile::tempdir().unwrap();
        let mat = |name: &str| ScannedMaterial {
            path: dir.path().join(name),
            name: name.into(),
            rel_path: String::new(),
            source: "quixel".into(),
            preview_path: None,
            maps: Vec::new(),
            meta: Default::default(),
            has_json: false,
            preview_cache: None,
            is_complete: true,
            missing_maps: Vec::new(),
        };
        let (a, b) = (mat("nature_rock_wd3efe3"), mat("3d_nature_xgndbge"));
        std::fs::create_dir_all(&a.path).unwrap();
        std::fs::write(a.path.join("wd3efe3.json"), br#"{"id": "wd3efe3", "name": "Small Mossy Rock"}"#).unwrap();
        let p = asset_payload(&[&a], 2, Renderer::Karma);
        assert_eq!(
            (p["action"].as_str(), p["name"].as_str()),
            (Some("import_asset"), Some("Small Mossy Rock wd3efe3"))
        );
        assert_eq!(
            (p["lod"].as_u64(), p["renderer"].as_str(), p["version"].as_u64()),
            (Some(2), Some("karma"), Some(2))
        );
        let p = asset_payload(&[&a, &b], 0, Renderer::Karma);
        let folders: Vec<&str> = p["folders"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(p["name"].as_str(), Some("assets"));
        assert_eq!(folders.len(), 2);
        assert!(folders[0].ends_with("/nature_rock_wd3efe3") && folders[1].ends_with("/3d_nature_xgndbge"));
        assert!(!folders[0].contains('\\'));
    }

    #[test]
    fn closed_port_is_unavailable() {
        let addr = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap(); // listener dropped
        assert!(!is_available_at(addr));
        assert!(send_to(addr, &json!({})).is_err());
    }
}
