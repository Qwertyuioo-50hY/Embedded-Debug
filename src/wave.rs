use crate::ui;
use serde::Serialize;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use tungstenite::protocol::WebSocket;
use tungstenite::Message;

const WS_ADDR: &str = "127.0.0.1:9527";

#[derive(Clone, Serialize)]
pub struct Channel {
    pub name: String,
    pub fs: f64,
    pub data: Vec<f64>,
}

#[derive(Clone, Serialize)]
pub struct WavePacket {
    pub algo: String,
    pub channels: Vec<Channel>,
}

#[derive(Default)]
pub struct WaveServer {
    clients: Arc<Mutex<Vec<WebSocket<TcpStream>>>>,
    last_packet: Arc<Mutex<Option<WavePacket>>>,
    viewer_proc: Option<Child>,
    started: bool,
}

impl WaveServer {
    fn ensure_server(&mut self) -> Result<(), String> {
        if self.started {
            return Ok(());
        }
        let listener =
            TcpListener::bind(WS_ADDR).map_err(|e| format!("Bind {} failed: {}", WS_ADDR, e))?;
        let clients = Arc::clone(&self.clients);
        let last_packet = Arc::clone(&self.last_packet);

        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_nodelay(true);
                if let Ok(mut ws) = tungstenite::accept(stream) {
                    if let Ok(guard) = last_packet.lock() {
                        if let Some(ref pkt) = *guard {
                            if let Ok(txt) = serde_json::to_string(pkt) {
                                let _ = ws.send(Message::Text(txt.into()));
                            }
                        }
                    }
                    if let Ok(mut list) = clients.lock() {
                        list.push(ws);
                    }
                }
            }
        });

        self.started = true;
        Ok(())
    }

    pub fn ensure_viewer_window(&mut self) {
        if let Some(ref mut child) = self.viewer_proc {
            if matches!(child.try_wait(), Ok(None)) {
                return;
            }
        }
        if let Some(bin) = find_viewer_exe() {
            let mut cmd = Command::new(&bin);
            if let Some(dir) = bin.parent() {
                cmd.current_dir(dir);
            }
            match cmd
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(child) => self.viewer_proc = Some(child),
                Err(e) => ui::err(&format!("Launch viewer: {}", e)),
            }
        } else {
            ui::err(&format!("viewer.exe missing (ws://{})", WS_ADDR));
        }
    }

    pub fn publish(&mut self, algo: &str, channels: Vec<Channel>) -> Result<(), String> {
        self.ensure_server()?;
        let pkt = WavePacket {
            algo: algo.to_string(),
            channels,
        };
        let json = serde_json::to_string(&pkt).map_err(|e| e.to_string())?;
        if let Ok(mut last) = self.last_packet.lock() {
            *last = Some(pkt);
        }
        self.broadcast_json(&json);
        self.ensure_viewer_window();
        Ok(())
    }

    pub fn update_algo(&mut self, algo: &str) {
        let maybe_json = if let Ok(mut guard) = self.last_packet.lock() {
            if let Some(ref mut pkt) = *guard {
                pkt.algo = algo.to_string();
                serde_json::to_string(pkt).ok()
            } else {
                None
            }
        } else {
            None
        };
        if let Some(json) = maybe_json {
            self.broadcast_json(&json);
        }
    }

    fn broadcast_json(&self, json: &str) {
        if let Ok(mut list) = self.clients.lock() {
            list.retain_mut(|ws| ws.send(Message::Text(json.to_string().into())).is_ok());
        }
    }

    pub fn shutdown(&mut self) {
        if let Some(ref mut child) = self.viewer_proc {
            let _ = child.kill();
        }
        self.viewer_proc = None;
    }
}

impl Drop for WaveServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn find_viewer_exe() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("viewer.exe"));
        }
    }
    candidates.push(PathBuf::from("build/viewer.exe"));
    candidates.push(PathBuf::from("build/viewer-target/release/viewer.exe"));
    candidates.into_iter().find(|p| p.is_file())
}
