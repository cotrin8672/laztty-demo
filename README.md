# laztty-demo

A demo of [laztty](https://github.com/cotrin8672/laztty)'s in-pane WebView: a lookalike of the first screen of [bottom (btm)](https://github.com/ClementTsang/bottom).
Only the graph plots are WebViews. The frames, axis labels, legends, and tables stay ordinary terminal cells, so the terminal and the GUI share one screen.

| laztty (WebView) | `--braille` (any terminal) |
| --- | --- |
| ![WebView graphs](docs/webview.png) | ![Braille graphs](docs/braille.png) |

## Run

```powershell
cargo run --release            # inside a laztty pane
cargo run --release -- --braille
```

Outside laztty (when `ORZMA_SOCK` is not set), the graphs fall back to braille. Press `q`, `Esc`, or `Ctrl+C` to quit.

## How it works

- The TUI is built with ratatui and sysinfo. Cells inside a graph keep the default background, so whatever is underneath shows through.
- Each graph gets its own page, registered with `register` (`kind: inline`, `interactive: false`) on the pane's socket. After every draw, the page is `mount`ed over the plot rectangle. Rectangles that have not changed are not resent.
- Once per second, the TUI sends the last 60 samples to each page with `emit`. The page draws them on a transparent canvas and slides each new sample in from the right edge until the next one arrives.

The protocol is described in [laztty's docs/protocol.md](https://github.com/cotrin8672/laztty/blob/main/docs/protocol.md).
