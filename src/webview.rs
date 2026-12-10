//! Places the graph pages under the TUI through laztty's per-pane orzma socket.
//! Protocol: https://github.com/cotrin8672/laztty/blob/main/docs/protocol.md

use anyhow::{Context, Result, ensure};
use ratatui::layout::Rect;
use serde_json::{Value, json};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    thread,
};
use uds_windows::UnixStream;

const HTML: &str = include_str!("graph.html");

struct View {
    handle: String,
    instance: String,
    placed: Rect,
}

pub struct Graphs {
    socket: UnixStream,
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
        let mut graphs = Self {
            socket,
            views: Vec::new(),
        };
        graphs.send(json!({ "op": "hello", "token": token }))?;
        for _ in 0..count {
            graphs.send(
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
            graphs.views.push(View {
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
        // Keep reading compositing notices so the host never stalls on a full socket.
        thread::spawn(move || for _ in reader.lines() {});
        Ok(graphs)
    }

    /// Mounts each page over its plot rectangle; unchanged rectangles are not resent.
    pub fn place(&mut self, plots: &[Rect]) -> Result<()> {
        for (i, &rect) in plots.iter().enumerate() {
            if self.views[i].placed == rect {
                continue;
            }
            self.views[i].placed = rect;
            let instance = self.views[i].instance.clone();
            if rect.is_empty() {
                self.send(json!({ "op": "unmount", "instance": instance }))?;
            } else {
                self.send(json!({
                    "op": "mount", "instance": instance,
                    "row": rect.y, "col": rect.x,
                    "rows": rect.height.min(200), "cols": rect.width.min(400),
                }))?;
            }
        }
        Ok(())
    }

    pub fn emit(&mut self, payloads: Vec<Value>) -> Result<()> {
        for (i, payload) in payloads.into_iter().enumerate() {
            let handle = self.views[i].handle.clone();
            self.send(
                json!({ "op": "emit", "handle": handle, "event": "data", "payload": payload }),
            )?;
        }
        Ok(())
    }

    fn send(&mut self, message: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&message)?;
        bytes.push(b'\n');
        self.socket.write_all(&bytes).context("write to ORZMA_SOCK")
    }
}
