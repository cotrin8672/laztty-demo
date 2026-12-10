//! Places the graph pages under the TUI through laztty's per-pane orzma socket.
//! Protocol: https://github.com/cotrin8672/laztty/blob/main/docs/protocol.md

use anyhow::{Context, Result, ensure};
use ratatui::layout::Rect;
use serde_json::{Value, json};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    sync::{Arc, Mutex},
    thread,
};
use uds_windows::UnixStream;

const HTML: &str = include_str!("graph.html");

struct View {
    handle: String,
    instance: String,
    placed: Rect,
}

/// The socket and the latest payload per page, shared with the reader thread that answers `ready`.
struct Shared {
    socket: UnixStream,
    latest: Vec<Value>,
}

impl Shared {
    fn send(&mut self, message: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&message)?;
        bytes.push(b'\n');
        self.socket.write_all(&bytes).context("write to ORZMA_SOCK")
    }
}

pub struct Graphs {
    shared: Arc<Mutex<Shared>>,
    views: Vec<View>,
}

impl Graphs {
    /// Registers one page per graph; each needs its own handle because `emit` reaches every page of a handle.
    pub fn connect(count: usize) -> Result<Self> {
        let path =
            env::var_os("ORZMA_SOCK").context("ORZMA_SOCK is not set (not running in laztty?)")?;
        let token = env::var("ORZMA_TOKEN").context("ORZMA_TOKEN is not set")?;
        let socket = UnixStream::connect(path).context("connect to ORZMA_SOCK")?;
        let mut reader = BufReader::new(socket.try_clone()?);
        let mut shared = Shared {
            socket,
            latest: vec![Value::Null; count],
        };
        shared.send(json!({ "op": "hello", "token": token }))?;
        let mut views = Vec::new();
        for _ in 0..count {
            shared.send(
                json!({ "op": "register", "kind": "inline", "interactive": false, "html": HTML }),
            )?;
            let mut line = String::new();
            reader
                .read_line(&mut line)
                .context("read the register reply")?;
            let reply: Value = serde_json::from_str(&line).context("parse the register reply")?;
            ensure!(
                reply["ok"] == true,
                "register a graph page: {}",
                reply["error"]
            );
            views.push(View {
                handle: reply["handle"]
                    .as_str()
                    .context("missing handle")?
                    .to_owned(),
                instance: reply["instance"]
                    .as_str()
                    .context("missing instance")?
                    .to_owned(),
                placed: Rect::default(),
            });
        }
        let shared = Arc::new(Mutex::new(shared));
        let handles: Vec<String> = views.iter().map(|v| v.handle.clone()).collect();
        let replier = Arc::clone(&shared);
        // Also keeps draining compositing notices so the host never stalls on a full socket.
        thread::spawn(move || {
            for line in reader.lines() {
                let Ok(message) =
                    line.map(|l| serde_json::from_str::<Value>(&l).unwrap_or_default())
                else {
                    return;
                };
                if message["op"] != "event" || message["event"] != "ready" {
                    continue;
                }
                let Some(i) = handles.iter().position(|h| message["handle"] == h.as_str()) else {
                    continue;
                };
                let mut shared = replier.lock().unwrap();
                let payload = shared.latest[i].clone();
                if !payload.is_null() {
                    let _ = shared.send(json!({ "op": "emit", "handle": handles[i], "event": "data", "payload": payload }));
                }
            }
        });
        Ok(Self { shared, views })
    }

    /// Mounts each page over its plot rectangle; unchanged rectangles are not resent.
    pub fn place(&mut self, plots: &[Rect]) -> Result<()> {
        let mut shared = self.shared.lock().unwrap();
        for (view, &rect) in self.views.iter_mut().zip(plots) {
            if view.placed == rect {
                continue;
            }
            view.placed = rect;
            if rect.is_empty() {
                shared.send(json!({ "op": "unmount", "instance": view.instance }))?;
            } else {
                shared.send(json!({
                    "op": "mount", "instance": view.instance,
                    "row": rect.y, "col": rect.x,
                    "rows": rect.height.min(200), "cols": rect.width.min(400),
                }))?;
            }
        }
        Ok(())
    }

    pub fn emit(&mut self, payloads: Vec<Value>) -> Result<()> {
        let mut shared = self.shared.lock().unwrap();
        for (view, payload) in self.views.iter().zip(&payloads) {
            shared.send(
                json!({ "op": "emit", "handle": view.handle, "event": "data", "payload": payload }),
            )?;
        }
        shared.latest = payloads;
        Ok(())
    }
}
