//! btm-like first screen. Inside laztty the graph plots are WebViews under the terminal cells;
//! elsewhere (or with `--braille`) they fall back to braille charts like btm.

mod webview;

use anyhow::Result;
use ratatui::{
    Frame,
    crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    symbols::Marker,
    text::Line,
    widgets::{Axis, Block, Chart, Dataset, GraphType, Paragraph, Row, Table},
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    env,
    time::{Duration, Instant},
};
use sysinfo::{Components, Disks, Networks, ProcessesToUpdate, System};

const SPAN: usize = 60;
const TICK: Duration = Duration::from_millis(1000);

// btm's default theme, as RGB so the WebView and the cells use the same colors.
const AVG: Color = Color::Rgb(255, 85, 85);
const CORES: [Color; 10] = [
    Color::Rgb(255, 119, 255),
    Color::Rgb(255, 255, 119),
    Color::Rgb(119, 255, 255),
    Color::Rgb(119, 255, 119),
    Color::Rgb(119, 119, 255),
    Color::Rgb(255, 119, 119),
    Color::Rgb(0, 205, 205),
    Color::Rgb(0, 205, 0),
    Color::Rgb(59, 120, 255),
    Color::Rgb(205, 0, 0),
];
const RAM: Color = Color::Rgb(255, 119, 255);
const SWAP: Color = Color::Rgb(255, 255, 119);
const RX: Color = Color::Rgb(119, 255, 255);
const TX: Color = Color::Rgb(119, 255, 119);
const BORDER: Color = Color::Gray;
const SELECTED: Color = Color::LightBlue;

struct Sample {
    cores: Vec<f64>,
    avg: f64,
    ram: f64,
    swap: f64,
    rx: f64,
    tx: f64,
}

struct Series {
    color: Color,
    values: Vec<f64>,
    fill: bool,
}

struct GraphData {
    max: f64,
    series: Vec<Series>,
}

struct App {
    sys: System,
    networks: Networks,
    disks: Disks,
    components: Components,
    history: VecDeque<Sample>,
    last: Instant,
    secs: f64,
}

impl App {
    fn new() -> Result<Self> {
        let mut app = Self {
            // new_all also reads every process's command line and environment (~0.75 s on Windows).
            sys: System::new()?,
            networks: Networks::new_with_refreshed_list()?,
            disks: Disks::new_with_refreshed_list()?,
            components: Components::new_with_refreshed_list()?,
            history: VecDeque::new(),
            last: Instant::now(),
            secs: 1.0,
        };
        // CPU usage and rates are deltas, so the first reading is only a baseline.
        app.refresh();
        app.history.clear();
        Ok(app)
    }

    fn refresh(&mut self) {
        self.secs = self.last.elapsed().as_secs_f64().max(0.001);
        self.last = Instant::now();
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        self.sys.refresh_processes(ProcessesToUpdate::All, true);
        self.networks.refresh(true);
        self.disks.refresh(true);
        self.components.refresh(true);
        let (rx, tx) = self
            .networks
            .values()
            .fold((0, 0), |(r, t), n| (r + n.received(), t + n.transmitted()));
        let pct = |used: u64, total: u64| {
            if total == 0 {
                0.0
            } else {
                used as f64 * 100.0 / total as f64
            }
        };
        self.history.push_back(Sample {
            cores: self.sys.cpus().iter().map(|c| c.usage() as f64).collect(),
            avg: self.sys.global_cpu_usage() as f64,
            ram: pct(self.sys.used_memory(), self.sys.total_memory()),
            swap: pct(self.sys.used_swap(), self.sys.total_swap()),
            rx: rx as f64 / self.secs,
            tx: tx as f64 / self.secs,
        });
        // Two extra samples let the WebView slide the newest one in from off-screen.
        while self.history.len() > SPAN + 2 {
            self.history.pop_front();
        }
    }

    fn column(&self, f: impl Fn(&Sample) -> f64) -> Vec<f64> {
        self.history.iter().map(f).collect()
    }

    /// CPU, memory and network graph data, shared by the braille fallback and the WebViews.
    fn graphs(&self) -> [GraphData; 3] {
        let cores = self.sys.cpus().len();
        let mut cpu: Vec<Series> = (0..cores)
            .map(|i| Series {
                color: CORES[i % CORES.len()],
                values: self.column(|s| s.cores.get(i).copied().unwrap_or(0.0)),
                fill: false,
            })
            .collect();
        cpu.push(Series {
            color: AVG,
            values: self.column(|s| s.avg),
            fill: true,
        });
        let line = |color, values| Series {
            color,
            values,
            fill: true,
        };
        let rx = self.column(|s| s.rx);
        let tx = self.column(|s| s.tx);
        let net_max = nice_max(rx.iter().chain(&tx).copied().fold(0.0, f64::max));
        [
            GraphData {
                max: 100.0,
                series: cpu,
            },
            GraphData {
                max: 100.0,
                series: vec![
                    line(RAM, self.column(|s| s.ram)),
                    line(SWAP, self.column(|s| s.swap)),
                ],
            },
            GraphData {
                max: net_max,
                series: vec![line(RX, rx), line(TX, tx)],
            },
        ]
    }
}

/// Rounds a byte rate up to 1/2/5 × 1024^k so the axis label stays readable.
fn nice_max(value: f64) -> f64 {
    let value = value.max(1024.0);
    let unit = 1024f64.powi(value.log(1024.0).floor() as i32);
    [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1024.0]
        .into_iter()
        .map(|m| m * unit)
        .find(|&m| m >= value)
        .unwrap_or(value)
}

fn bytes(value: f64) -> String {
    let mut value = value;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if value < 1024.0 || unit == "TiB" {
            return if unit == "B" {
                format!("{value:.0}{unit}")
            } else {
                format!("{value:.1}{unit}")
            };
        }
        value /= 1024.0;
    }
    unreachable!()
}

fn hex(color: Color) -> String {
    match color {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        _ => "#ffffff".into(),
    }
}

fn payload(data: &GraphData) -> Value {
    json!({
        "max": data.max,
        "span": SPAN,
        "interval_ms": TICK.as_millis() as u64,
        "series": data.series.iter().map(|s| json!({ "color": hex(s.color), "values": s.values, "fill": s.fill })).collect::<Vec<_>>(),
    })
}

fn block(title: &str, color: Color) -> Block<'_> {
    Block::bordered()
        .title(format!(" {title} "))
        .border_style(Style::new().fg(color))
}

/// Draws a btm-style time graph and returns the plot rectangle (axes excluded).
/// With `overlay` the plot cells stay at the default background so the WebView shows through.
fn graph(
    f: &mut Frame,
    area: Rect,
    title: &str,
    data: &GraphData,
    top: String,
    legend: Vec<Line>,
    overlay: bool,
) -> Rect {
    let b = block(title, BORDER);
    let inner = b.inner(area);
    f.render_widget(b, area);
    let bottom = if title == "Network" { "0B/s" } else { "0%" };
    let label_w = top.len().max(bottom.len()) as u16;
    if inner.width <= label_w + 4 || inner.height < 4 {
        return Rect::default();
    }
    let plot = Rect::new(
        inner.x + label_w + 1,
        inner.y,
        inner.width - label_w - 1,
        inner.height - 2,
    );
    let dim = Style::new().fg(BORDER);
    let buf = f.buffer_mut();
    buf.set_string(inner.x + label_w - top.len() as u16, plot.y, &top, dim);
    buf.set_string(
        inner.x + label_w - bottom.len() as u16,
        plot.bottom() - 1,
        bottom,
        dim,
    );
    for y in plot.top()..plot.bottom() {
        buf.set_string(inner.x + label_w, y, "│", dim);
    }
    buf.set_string(inner.x + label_w, plot.bottom(), "└", dim);
    buf.set_string(plot.x, plot.bottom(), "─".repeat(plot.width as usize), dim);
    buf.set_string(plot.x, plot.bottom() + 1, "60s", dim);
    buf.set_string(plot.right() - 2, plot.bottom() + 1, "0s", dim);

    if !overlay {
        let points: Vec<Vec<(f64, f64)>> = data
            .series
            .iter()
            .map(|s| {
                let n = s.values.len();
                s.values
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| ((SPAN + i + 1) as f64 - n as f64, v))
                    .collect()
            })
            .collect();
        let datasets = data
            .series
            .iter()
            .zip(&points)
            .map(|(s, p)| {
                Dataset::default()
                    .marker(Marker::Braille)
                    .graph_type(GraphType::Line)
                    .style(Style::new().fg(s.color))
                    .data(p)
            })
            .collect();
        let chart = Chart::new(datasets)
            .x_axis(Axis::default().bounds([0.0, SPAN as f64]))
            .y_axis(Axis::default().bounds([0.0, data.max]));
        f.render_widget(chart, plot);
    }

    let legend_w = legend.iter().map(Line::width).max().unwrap_or(0) as u16;
    let legend_h = legend.len() as u16;
    let legend_area = Rect::new(
        plot.right().saturating_sub(legend_w + 1).max(plot.x),
        plot.y,
        legend_w.min(plot.width),
        legend_h.min(plot.height),
    );
    f.render_widget(Paragraph::new(legend), legend_area);
    plot
}

fn header(cells: Vec<&str>) -> Row<'_> {
    Row::new(cells).style(Style::new().fg(SELECTED).bold())
}

fn draw(f: &mut Frame, app: &App, overlay: bool) -> [Rect; 3] {
    let [top, middle, bottom] = Layout::vertical([
        Constraint::Ratio(3, 10),
        Constraint::Ratio(4, 10),
        Constraint::Ratio(3, 10),
    ])
    .areas(f.area());
    let [cpu_area, cpu_legend] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(18)]).areas(top);
    let [mem_area, side] =
        Layout::horizontal([Constraint::Ratio(4, 7), Constraint::Ratio(3, 7)]).areas(middle);
    let [temp_area, disk_area] =
        Layout::vertical([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)]).areas(side);
    let [net_area, proc_area] =
        Layout::horizontal([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)]).areas(bottom);

    let [cpu, mem, net] = app.graphs();
    let latest = app.history.back();

    // CPU
    let cpu_plot = graph(f, cpu_area, "CPU", &cpu, "100%".into(), vec![], overlay);
    let mut rows = vec![Row::new(["All", ""])];
    rows.push(
        Row::new([
            "AVG".to_string(),
            format!("{:.0}%", latest.map_or(0.0, |s| s.avg)),
        ])
        .fg(AVG),
    );
    for (i, s) in cpu.series.iter().filter(|s| !s.fill).enumerate() {
        rows.push(
            Row::new([
                format!("CPU{i}"),
                format!("{:.0}%", s.values.last().unwrap_or(&0.0)),
            ])
            .fg(s.color),
        );
    }
    f.render_widget(
        Table::new(rows, [Constraint::Min(5), Constraint::Length(5)])
            .header(header(vec!["CPU", "Use"]))
            .block(Block::bordered().border_style(BORDER)),
        cpu_legend,
    );

    // Memory
    let (used, total) = (app.sys.used_memory() as f64, app.sys.total_memory() as f64);
    let (sused, stotal) = (app.sys.used_swap() as f64, app.sys.total_swap() as f64);
    let mem_legend = vec![
        Line::from(format!(
            "RAM:{:>4.0}%   {}/{}",
            latest.map_or(0.0, |s| s.ram),
            bytes(used),
            bytes(total)
        ))
        .fg(RAM),
        Line::from(format!(
            "SWP:{:>4.0}%   {}/{}",
            latest.map_or(0.0, |s| s.swap),
            bytes(sused),
            bytes(stotal)
        ))
        .fg(SWAP),
    ];
    let mem_plot = graph(
        f,
        mem_area,
        "Memory",
        &mem,
        "100%".into(),
        mem_legend,
        overlay,
    );

    // Network
    let (total_rx, total_tx) = app.networks.values().fold((0, 0), |(r, t), n| {
        (r + n.total_received(), t + n.total_transmitted())
    });
    let net_legend = vec![
        Line::from(format!(
            "RX: {:<11} All: {}",
            format!("{}/s", bytes(latest.map_or(0.0, |s| s.rx))),
            bytes(total_rx as f64)
        ))
        .fg(RX),
        Line::from(format!(
            "TX: {:<11} All: {}",
            format!("{}/s", bytes(latest.map_or(0.0, |s| s.tx))),
            bytes(total_tx as f64)
        ))
        .fg(TX),
    ];
    let net_plot = graph(
        f,
        net_area,
        "Network",
        &net,
        format!("{}/s", bytes(net.max)),
        net_legend,
        overlay,
    );

    // Temperatures
    let temps = app.components.iter().map(|c| {
        Row::new([
            c.label().to_string(),
            c.temperature()
                .map_or("N/A".into(), |t| format!("{t:.0}°C")),
        ])
    });
    f.render_widget(
        Table::new(temps, [Constraint::Min(10), Constraint::Length(6)])
            .header(header(vec!["Sensor", "Temp"]))
            .block(block("Temperatures", BORDER)),
        temp_area,
    );

    // Disks
    let disks = app.disks.iter().map(|d| {
        let usage = d.usage();
        let total = d.total_space() as f64;
        let free = d.available_space() as f64;
        Row::new([
            d.name().to_string_lossy().into_owned(),
            d.mount_point().display().to_string(),
            format!(
                "{:.0}%",
                if total > 0.0 {
                    (total - free) * 100.0 / total
                } else {
                    0.0
                }
            ),
            bytes(free),
            bytes(total),
            format!("{}/s", bytes(usage.read_bytes as f64 / app.secs)),
            format!("{}/s", bytes(usage.written_bytes as f64 / app.secs)),
        ])
    });
    let widths = [
        Constraint::Min(6),
        Constraint::Min(6),
        Constraint::Length(5),
        Constraint::Length(9),
        Constraint::Length(9),
        Constraint::Length(10),
        Constraint::Length(10),
    ];
    f.render_widget(
        Table::new(disks, widths)
            .header(header(vec![
                "Disk", "Mount", "Used", "Free", "Total", "R/s", "W/s",
            ]))
            .block(block("Disks", BORDER)),
        disk_area,
    );

    // Processes: btm's default widget, so it carries the selected border and row.
    let cores = app.sys.cpus().len().max(1) as f32;
    let total_mem = app.sys.total_memory().max(1) as f64;
    let mut procs: Vec<_> = app.sys.processes().values().collect();
    procs.sort_by(|a, b| b.cpu_usage().total_cmp(&a.cpu_usage()));
    let rows = procs
        .iter()
        .take(proc_area.height as usize)
        .enumerate()
        .map(|(i, p)| {
            let io = p.disk_usage();
            let row = Row::new([
                p.pid().to_string(),
                p.name().to_string_lossy().into_owned(),
                format!("{:.1}%", p.cpu_usage() / cores),
                format!("{:.1}%", p.memory() as f64 * 100.0 / total_mem),
                format!("{}/s", bytes(io.read_bytes as f64 / app.secs)),
                format!("{}/s", bytes(io.written_bytes as f64 / app.secs)),
                bytes(io.total_read_bytes as f64),
                bytes(io.total_written_bytes as f64),
                p.status().to_string(),
            ]);
            if i == 0 {
                row.style(Style::new().bg(SELECTED).fg(Color::Black))
            } else {
                row
            }
        });
    let widths = [
        Constraint::Length(7),
        Constraint::Min(10),
        Constraint::Length(6),
        Constraint::Length(6),
        Constraint::Length(10),
        Constraint::Length(10),
        Constraint::Length(9),
        Constraint::Length(9),
        Constraint::Length(8),
    ];
    f.render_widget(
        Table::new(rows, widths)
            .header(header(vec![
                "PID", "Name", "CPU%▼", "Mem%", "R/s", "W/s", "T.Read", "T.Write", "State",
            ]))
            .block(block("Processes", SELECTED)),
        proc_area,
    );

    [cpu_plot, mem_plot, net_plot]
}

fn main() -> Result<()> {
    let mut app = App::new()?;
    let (mut graphs, note) = if env::args().any(|a| a == "--braille") {
        (None, None)
    } else {
        match webview::Graphs::connect(3) {
            Ok(graphs) => (Some(graphs), None),
            Err(error) => (
                None,
                Some(format!(
                    "WebView graphs unavailable, used braille: {error:#}"
                )),
            ),
        }
    };
    let mut terminal = ratatui::init();
    let result = (|| -> Result<()> {
        let mut next = Instant::now() + sysinfo::MINIMUM_CPU_UPDATE_INTERVAL;
        loop {
            let ticked = Instant::now() >= next;
            if ticked {
                app.refresh();
                next += TICK;
            }
            let mut plots = [Rect::default(); 3];
            terminal.draw(|f| plots = draw(f, &app, graphs.is_some()))?;
            if let Some(graphs) = &mut graphs {
                graphs.place(&plots)?;
                if ticked {
                    graphs.emit(app.graphs().iter().map(payload).collect())?;
                }
            }
            if event::poll(next.saturating_duration_since(Instant::now()))?
                && let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
                && (matches!(key.code, KeyCode::Char('q') | KeyCode::Esc)
                    || (key.code == KeyCode::Char('c')
                        && key.modifiers.contains(KeyModifiers::CONTROL)))
            {
                return Ok(());
            }
        }
    })();
    ratatui::restore();
    if let Some(note) = note {
        eprintln!("{note}");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_and_byte_labels() {
        assert_eq!(nice_max(0.0), 1024.0);
        assert_eq!(nice_max(1500.0), 2048.0);
        assert_eq!(nice_max(3.0 * 1024.0 * 1024.0), 5.0 * 1024.0 * 1024.0);
        assert_eq!(nice_max(900.0 * 1024.0), 1024.0 * 1024.0);
        assert_eq!(bytes(512.0), "512B");
        assert_eq!(bytes(1536.0), "1.5KiB");
    }
}
