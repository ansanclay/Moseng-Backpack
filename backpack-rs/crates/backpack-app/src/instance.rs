//! Import by dropping files on the app's icon.
//!
//! Windows starts a program with the dropped paths as arguments when files
//! are dropped on its executable, a shortcut or a pinned taskbar button
//! (where the Windows version supports it). If the app is already running,
//! that second process hands the paths to the running window over a
//! loopback socket and exits, so they land in the open app's Importer
//! instead of a second window. The running app only *offers* the files —
//! nothing is copied until Import is pressed — so a local client can't do
//! more than fill the Importer.

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

/// Loopback port of the running app (next to the Houdini bridge's 29700).
pub const PORT: u16 = 29711;
const BANNER: &[u8] = b"MOSENG-BACKPACK 1\n";
const ACK: &[u8] = b"OK\n";
/// Largest hand-off accepted (a few thousand paths).
const MAX_BYTES: u64 = 4 << 20;

fn addr(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

/// Hand `paths` to a running instance; `true` once it confirmed them.
/// Anything else on the port (no banner) is left alone.
pub fn forward(port: u16, paths: &[PathBuf]) -> bool {
    let Ok(mut stream) = TcpStream::connect_timeout(&addr(port), Duration::from_millis(400)) else { return false };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut banner = vec![0u8; BANNER.len()];
    if stream.read_exact(&mut banner).is_err() || banner != BANNER {
        return false;
    }
    // The running window may come to the front (the user just dropped files).
    crate::platform::allow_foreground();
    let list: Vec<String> = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let Ok(json) = serde_json::to_vec(&list) else { return false };
    if stream.write_all(&json).is_err() || stream.shutdown(Shutdown::Write).is_err() {
        return false;
    }
    let mut ack = vec![0u8; ACK.len()];
    stream.read_exact(&mut ack).is_ok() && ack == ACK
}

/// Accept hand-offs on `port`; `None` if another instance (or program)
/// already listens there.
pub fn listen(port: u16, ctx: egui::Context) -> Option<Receiver<Vec<PathBuf>>> {
    let listener = TcpListener::bind(addr(port)).ok()?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (tx, ctx) = (tx.clone(), ctx.clone());
            // One thread per client, so a stuck one can't block the next.
            std::thread::spawn(move || {
                if let Some(paths) = serve(stream)
                    && tx.send(paths).is_ok()
                {
                    ctx.request_repaint();
                }
            });
        }
    });
    Some(rx)
}

fn serve(mut stream: TcpStream) -> Option<Vec<PathBuf>> {
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    stream.write_all(BANNER).ok()?;
    let mut buf = Vec::new();
    (&mut stream).take(MAX_BYTES).read_to_end(&mut buf).ok()?;
    let list: Vec<String> = serde_json::from_slice(&buf).ok()?;
    stream.write_all(ACK).ok()?;
    Some(list.into_iter().map(PathBuf::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn free_port() -> u16 {
        TcpListener::bind(addr(0)).unwrap().local_addr().unwrap().port()
    }

    #[test]
    fn a_second_launch_hands_its_paths_to_the_running_app() {
        let port = free_port();
        let rx = listen(port, egui::Context::default()).expect("port is free");
        assert!(listen(port, egui::Context::default()).is_none(), "only one instance listens");
        let paths = vec![PathBuf::from(r"C:\drops\rock_albedo.png"), PathBuf::from(r"D:\한글 폴더\노말.exr")];
        assert!(forward(port, &paths));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), paths);
    }

    #[test]
    fn nothing_listening_or_a_stranger_means_no_hand_off() {
        let port = free_port();
        assert!(!forward(port, &[PathBuf::from("a.png")]));
        // Some other program on the port: no banner, so nothing is sent.
        let stranger = TcpListener::bind(addr(port)).unwrap();
        let t = std::thread::spawn(move || {
            let (mut s, _) = stranger.accept().unwrap();
            let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
        });
        assert!(!forward(port, &[PathBuf::from("a.png")]));
        t.join().unwrap();
    }
}
