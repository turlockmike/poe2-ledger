//! Lightweight built-in loopback companion web app (`127.0.0.1:47821`) using pure `std::net`.
//! Gives Mike an interactive control panel for his 2nd monitor:
//! - Take live HUD screenshot (`latest_hud.png`), preview inline, open folder in Explorer
//! - Toggle HUD overlay, refresh poe.ninja prices, adjust min-div floor
//! - Browse Stash net worth per tab + item breakdown, and Per-Map Runs (`runs.jsonl`) profit/hr

use poe2_core::state::{MapRunRecord, PlayerState};
use serde::Serialize;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

#[derive(Debug, Clone)]
pub enum WebCmd {
    TakeScreenshot,
    ToggleHud,
    RefreshPrices,
    OpenDiagFolder,
    SetFloorDiv(f64),
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CompanionSnapshot {
    pub league: String,
    pub ex_per_div: f64,
    pub chaos_per_div: f64,
    pub price_items: usize,
    pub hud_enabled: bool,
    pub poe_attached: bool,
    pub current_zone: Option<String>,
    pub last_draw_ms: Option<u64>,
    pub floor_div: f64,
    pub diag_seq: u64,
    pub session_div_per_hr: f64,
    pub state: PlayerState,
    pub recent_runs: Vec<MapRunRecord>,
}

pub fn spawn_companion_server(
    port: u16,
    state_dir: PathBuf,
    snapshot: Arc<Mutex<CompanionSnapshot>>,
    cmd_tx: mpsc::Sender<WebCmd>,
) -> anyhow::Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let actual_port = listener.local_addr()?.port();

    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let snap = Arc::clone(&snapshot);
            let tx = cmd_tx.clone();
            let sdir = state_dir.clone();
            std::thread::spawn(move || {
                let _ = handle_client(stream, &sdir, &snap, &tx);
            });
        }
    });

    Ok(actual_port)
}

fn handle_client(
    mut stream: TcpStream,
    state_dir: &Path,
    snapshot: &Arc<Mutex<CompanionSnapshot>>,
    cmd_tx: &mpsc::Sender<WebCmd>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line)? == 0 {
        return Ok(());
    }
    // Drain headers
    let mut hdr = String::new();
    loop {
        hdr.clear();
        let n = reader.read_line(&mut hdr)?;
        if n == 0 || hdr == "\r\n" || hdr == "\n" {
            break;
        }
    }

    let parts: Vec<&str> = req_line.split_whitespace().collect();
    let method = parts.first().copied().unwrap_or("GET");
    let raw_path = parts.get(1).copied().unwrap_or("/");
    let (path, query) = raw_path.split_once('?').unwrap_or((raw_path, ""));

    match (method, path) {
        ("GET", "/") => send_bytes(&mut stream, "200 OK", "text/html; charset=utf-8", DASHBOARD_HTML.as_bytes()),
        ("GET", "/api/data") => {
            let json = {
                let guard = snapshot.lock().unwrap();
                serde_json::to_vec(&*guard).unwrap_or_else(|_| b"{}".to_vec())
            };
            send_bytes(&mut stream, "200 OK", "application/json", &json)
        }
        ("GET", "/api/screenshot/hud.png") => {
            let p = state_dir.join("diag").join("latest_hud.png");
            match std::fs::read(&p) {
                Ok(bytes) => send_bytes(&mut stream, "200 OK", "image/png", &bytes),
                Err(_) => send_bytes(&mut stream, "404 Not Found", "text/plain", b"No HUD screenshot yet"),
            }
        }
        ("GET", "/api/screenshot/raw.png") => {
            let p = state_dir.join("diag").join("latest.png");
            match std::fs::read(&p) {
                Ok(bytes) => send_bytes(&mut stream, "200 OK", "image/png", &bytes),
                Err(_) => send_bytes(&mut stream, "404 Not Found", "text/plain", b"No raw screenshot yet"),
            }
        }
        ("POST", "/api/screenshot") => {
            let _ = cmd_tx.send(WebCmd::TakeScreenshot);
            send_bytes(&mut stream, "200 OK", "application/json", br#"{"ok":true}"#)
        }
        ("POST", "/api/toggle") => {
            let _ = cmd_tx.send(WebCmd::ToggleHud);
            send_bytes(&mut stream, "200 OK", "application/json", br#"{"ok":true}"#)
        }
        ("POST", "/api/refresh-prices") => {
            let _ = cmd_tx.send(WebCmd::RefreshPrices);
            send_bytes(&mut stream, "200 OK", "application/json", br#"{"ok":true}"#)
        }
        ("POST", "/api/open-diag") => {
            let _ = cmd_tx.send(WebCmd::OpenDiagFolder);
            send_bytes(&mut stream, "200 OK", "application/json", br#"{"ok":true}"#)
        }
        ("POST", "/api/floor") => {
            if let Some(val) = query.strip_prefix("div=").and_then(|v| v.parse::<f64>().ok()) {
                let _ = cmd_tx.send(WebCmd::SetFloorDiv(val.max(0.0)));
            }
            send_bytes(&mut stream, "200 OK", "application/json", br#"{"ok":true}"#)
        }
        _ => send_bytes(&mut stream, "404 Not Found", "text/plain", b"Not Found"),
    }
}

fn send_bytes(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

const DASHBOARD_HTML: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>poe2-hud Companion</title>
<style>
  :root {
    --bg: #0c0e14; --panel: #151923; --panel2: #1b202d; --border: #283042;
    --text: #e6e9f2; --muted: #8b94ab; --gold: #f3c969;
    --grey: #a8acb8; --yellow: #fff078; --green: #4df273; --red: #ff6b6b;
  }
  * { box-sizing: border-box; }
  body { margin: 0; background: var(--bg); color: var(--text); font-family: "Segoe UI", system-ui, sans-serif; font-size: 13px; }
  header {
    background: var(--panel); border-bottom: 1px solid var(--border);
    padding: 12px 18px; display: flex; flex-wrap: wrap; gap: 12px; align-items: center; justify-content: space-between;
  }
  .brand { display: flex; align-items: center; gap: 10px; }
  .brand h1 { margin: 0; font-size: 16px; color: var(--gold); letter-spacing: 0.3px; }
  .pill { font-size: 11px; padding: 3px 8px; border-radius: 99px; background: var(--panel2); border: 1px solid var(--border); color: var(--muted); }
  .pill.ok { color: var(--green); border-color: rgba(77,242,115,0.4); }
  .pill.off { color: var(--red); border-color: rgba(255,107,107,0.4); }
  .actions { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
  button {
    background: var(--panel2); color: var(--text); border: 1px solid var(--border);
    padding: 7px 12px; border-radius: 6px; font-size: 12.5px; font-weight: 600; cursor: pointer;
    transition: all 0.12s;
  }
  button:hover { border-color: var(--gold); color: var(--gold); }
  button.primary { background: #263322; border-color: rgba(77,242,115,0.55); color: var(--green); }
  button.primary:hover { background: #2e4229; }
  select { background: var(--panel2); color: var(--text); border: 1px solid var(--border); border-radius: 6px; padding: 6px 8px; font-size: 12px; }
  main { max-width: 1440px; margin: 0 auto; padding: 16px 18px 36px; display: grid; gap: 16px; }
  .kpis { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 12px; }
  .kpi { background: var(--panel); border: 1px solid var(--border); border-radius: 9px; padding: 12px 14px; }
  .kpi .lbl { font-size: 11px; color: var(--muted); text-transform: uppercase; letter-spacing: 0.5px; }
  .kpi .val { font-size: 22px; font-weight: 700; margin-top: 4px; color: var(--gold); }
  .kpi .sub { font-size: 11.5px; color: var(--muted); margin-top: 2px; }
  .grid2 { display: grid; grid-template-columns: 1.15fr 1fr; gap: 16px; align-items: start; }
  @media (max-width: 980px) { .grid2 { grid-template-columns: 1fr; } }
  .card { background: var(--panel); border: 1px solid var(--border); border-radius: 10px; padding: 14px 16px; }
  .card h2 { margin: 0 0 10px; font-size: 14px; color: var(--gold); display: flex; justify-content: space-between; align-items: center; }
  .tab-pills { display: flex; flex-wrap: wrap; gap: 6px; margin-bottom: 10px; }
  .tab-pill { padding: 5px 10px; font-size: 12px; border-radius: 6px; background: var(--panel2); border: 1px solid var(--border); cursor: pointer; }
  .tab-pill.active { border-color: var(--gold); color: var(--gold); background: #242b3d; }
  table { width: 100%; border-collapse: collapse; font-size: 12.5px; }
  th { text-align: left; color: var(--muted); font-weight: 600; padding: 6px 8px; border-bottom: 1px solid var(--border); font-size: 11px; text-transform: uppercase; }
  td { padding: 6px 8px; border-bottom: 1px solid rgba(255,255,255,0.05); }
  td.num, th.num { text-align: right; font-variant-numeric: tabular-nums; }
  .c-low { color: var(--grey); }
  .c-med { color: var(--yellow); font-weight: 600; }
  .c-hi { color: var(--green); font-weight: 700; }
  .shot-wrap { background: #080a0f; border: 1px solid var(--border); border-radius: 8px; overflow: hidden; min-height: 200px; display: flex; align-items: center; justify-content: center; }
  .shot-wrap img { width: 100%; height: auto; display: block; cursor: zoom-in; }
  .shot-bar { display: flex; gap: 8px; margin-bottom: 10px; align-items: center; }
  .empty { color: var(--muted); padding: 24px; text-align: center; }
</style>
</head>
<body>
<header>
  <div class="brand">
    <h1>poe2-hud Companion</h1>
    <span class="pill" id="leaguePill">...</span>
    <span class="pill" id="attachPill">...</span>
    <span class="pill" id="zonePill">Zone: -</span>
  </div>
  <div class="actions">
    <button class="primary" onclick="takeShot()">Take HUD Screenshot</button>
    <button id="toggleBtn" onclick="post('/api/toggle')">HUD: ON</button>
    <button onclick="post('/api/refresh-prices')">Refresh Prices</button>
    <button onclick="post('/api/open-diag')">Open Diag Folder</button>
    <select id="floorSel" onchange="setFloor(this.value)" title="Minimum stack value shown on HUD">
      <option value="0">Show: All (&ge;0.01d)</option>
      <option value="0.1">Hide &lt;0.10d</option>
      <option value="0.5">Hide &lt;0.50d</option>
      <option value="1">Only &ge;1.0d</option>
    </select>
  </div>
</header>

<main>
  <div class="kpis">
    <div class="kpi"><div class="lbl">Stash Net Worth</div><div class="val" id="kStash">0d</div><div class="sub" id="kTabs">0 tabs scanned</div></div>
    <div class="kpi"><div class="lbl">Inventory Value</div><div class="val" id="kInv">0d</div><div class="sub" id="kInvItems">0 items</div></div>
    <div class="kpi"><div class="lbl">Session Pace</div><div class="val" id="kPace">0.0d/hr</div><div class="sub" id="kRuns">0 maps logged</div></div>
    <div class="kpi"><div class="lbl">Exchange Rates</div><div class="val" id="kRates">-</div><div class="sub" id="kDraw">Draw: -</div></div>
  </div>

  <div class="grid2">
    <div class="card">
      <h2>
        <span>Stash Breakdown</span>
        <span style="font-size:11.5px;color:var(--muted)" id="tabSum"></span>
      </h2>
      <div class="tab-pills" id="tabPills"></div>
      <div style="max-height:460px;overflow:auto">
        <table>
          <thead><tr><th>Item</th><th class="num">Qty</th><th class="num">Unit</th><th class="num">Total</th></tr></thead>
          <tbody id="stashBody"><tr><td colspan="4" class="empty">Open a specialty stash tab in PoE2 to populate.</td></tr></tbody>
        </table>
      </div>
    </div>

    <div class="card">
      <h2>
        <span>Live HUD Screenshot</span>
        <span style="font-size:11px;color:var(--muted)" id="shotStatus"></span>
      </h2>
      <div class="shot-bar">
        <button class="primary" onclick="takeShot()">Capture Now (HUD)</button>
        <button onclick="switchShot('hud')">With HUD</button>
        <button onclick="switchShot('raw')">Clean Game</button>
        <button onclick="post('/api/open-diag')">Open Folder</button>
      </div>
      <div class="shot-wrap" id="shotWrap">
        <span class="empty">Click "Capture Now" or press Alt+Shift+F in game.</span>
      </div>
    </div>
  </div>

  <div class="card">
    <h2><span>Recent Map Runs (runs.jsonl)</span></h2>
    <table>
      <thead><tr><th>Area</th><th>Waystone</th><th class="num">Time</th><th class="num">Gross</th><th class="num">Cost</th><th class="num">Net</th><th class="num">Pace</th></tr></thead>
      <tbody id="runsBody"><tr><td colspan="7" class="empty">No completed map runs recorded yet.</td></tr></tbody>
    </table>
  </div>
</main>

<script>
let selectedTab = null;
let shotKind = 'hud';
let lastDiagSeq = -1;
let lastData = null;

function cls(d) { return d > 5 ? 'c-hi' : (d >= 1 ? 'c-med' : 'c-low'); }
function fmtD(d) { return d >= 100 ? Math.round(d) + 'd' : d.toFixed(2) + 'd'; }

async function post(url) {
  await fetch(url, { method: 'POST' });
  setTimeout(poll, 250);
}

async function takeShot() {
  document.getElementById('shotStatus').textContent = 'Capturing...';
  await fetch('/api/screenshot', { method: 'POST' });
  setTimeout(() => { poll(true); }, 350);
}

function setFloor(v) { post('/api/floor?div=' + encodeURIComponent(v)); }

function switchShot(k) {
  shotKind = k;
  refreshImg(Date.now());
}

function refreshImg(nonce) {
  const wrap = document.getElementById('shotWrap');
  const url = `/api/screenshot/${shotKind}.png?t=${nonce}`;
  const img = new Image();
  img.onload = () => {
    wrap.innerHTML = '';
    img.onclick = () => window.open(url, '_blank');
    wrap.appendChild(img);
    document.getElementById('shotStatus').textContent = `${shotKind === 'hud' ? 'With HUD' : 'Clean'} · click to zoom`;
  };
  img.onerror = () => {};
  img.src = url;
}

function renderStash(st) {
  const tabs = Object.values(st.stash || {}).sort((a, b) => b.total_div - a.total_div);
  const pills = document.getElementById('tabPills');
  pills.innerHTML = '';
  if (!tabs.length) return;
  if (!selectedTab || !st.stash[selectedTab]) selectedTab = tabs[0].kind;

  for (const t of tabs) {
    const el = document.createElement('button');
    el.className = 'tab-pill' + (t.kind === selectedTab ? ' active' : '');
    el.textContent = `${t.kind} (${fmtD(t.total_div)})`;
    el.onclick = () => { selectedTab = t.kind; renderStash(st); };
    pills.appendChild(el);
  }

  const cur = st.stash[selectedTab];
  document.getElementById('tabSum').textContent = `${cur.kind}: ${fmtD(cur.total_div)} (${cur.items.length} items)`;
  const tb = document.getElementById('stashBody');
  tb.innerHTML = cur.items.map(it => `
    <tr>
      <td>${it.name}</td>
      <td class="num">${it.count}</td>
      <td class="num ${cls(it.unit_div)}">${fmtD(it.unit_div)}</td>
      <td class="num ${cls(it.total_div)}">${fmtD(it.total_div)}</td>
    </tr>
  `).join('');
}

function renderRuns(runs) {
  const tb = document.getElementById('runsBody');
  if (!runs || !runs.length) return;
  tb.innerHTML = [...runs].reverse().map(r => {
    const ws = r.waystone ? `T${r.waystone.tier || '?'} (${(r.waystone.mods || []).length}m)` : '-';
    const mins = (r.active_s / 60).toFixed(1) + 'm';
    return `<tr>
      <td>${r.area} (L${r.area_level})</td>
      <td>${ws}</td>
      <td class="num">${mins}</td>
      <td class="num">${fmtD(r.gross_div)}</td>
      <td class="num">${fmtD(r.cost_div)}</td>
      <td class="num ${cls(r.net_div)}">${r.net_div >= 0 ? '+' : ''}${fmtD(r.net_div)}</td>
      <td class="num ${cls(r.div_per_hr)}">${r.div_per_hr.toFixed(1)}d/hr</td>
    </tr>`;
  }).join('');
}

async function poll(forceImg = false) {
  try {
    const res = await fetch('/api/data');
    const d = await res.json();
    lastData = d;

    document.getElementById('leaguePill').textContent = d.league || 'Standard';
    const ap = document.getElementById('attachPill');
    ap.textContent = d.poe_attached ? 'PoE2 Attached' : 'Waiting for PoE2';
    ap.className = 'pill ' + (d.poe_attached ? 'ok' : 'off');
    document.getElementById('zonePill').textContent = 'Zone: ' + (d.current_zone || '-');

    const tbtn = document.getElementById('toggleBtn');
    tbtn.textContent = d.hud_enabled ? 'HUD: ON' : 'HUD: OFF';

    document.getElementById('kStash').textContent = fmtD(d.state.stash_total_div || 0);
    document.getElementById('kTabs').textContent = `${Object.keys(d.state.stash || {}).length} tabs scanned`;
    document.getElementById('kInv').textContent = fmtD(d.state.inventory_total_div || 0);
    document.getElementById('kInvItems').textContent = `${(d.state.inventory || []).length} items`;
    document.getElementById('kPace').textContent = `${(d.session_div_per_hr || 0).toFixed(1)}d/hr`;
    document.getElementById('kRuns').textContent = `${(d.recent_runs || []).length} maps logged`;
    document.getElementById('kRates').textContent = d.ex_per_div ? `${Math.round(d.ex_per_div)} ex / ${d.chaos_per_div.toFixed(1)} c` : 'Loading...';
    document.getElementById('kDraw').textContent = d.last_draw_ms != null ? `Last HUD draw: ${d.last_draw_ms} ms` : 'Draw: idle';

    renderStash(d.state);
    renderRuns(d.recent_runs);

    if (forceImg || d.diag_seq !== lastDiagSeq) {
      lastDiagSeq = d.diag_seq;
      refreshImg(Date.now());
    }
  } catch (e) {}
}

poll(true);
setInterval(poll, 1500);
</script>
</body>
</html>
"##;
