#pragma once
#include <pgmspace.h>

const char INDEX_HTML[] PROGMEM = R"rawliteral(<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1">
<title>artnet2dmx ESP8266</title>
<style>
  :root{--bg:#111418;--card:#1b2028;--fg:#e6edf3;--muted:#8b949e;--acc:#3b82f6;--ok:#22c55e;--warn:#f59e0b;--err:#ef4444;--bd:#2d333b}
  *{box-sizing:border-box}
  body{margin:0;padding:14px;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;background:var(--bg);color:var(--fg);font-size:15px}
  .wrap{max-width:640px;margin:0 auto;display:grid;gap:14px}
  .card{background:var(--card);border:1px solid var(--bd);border-radius:10px;padding:14px}
  h1{margin:0 0 6px;font-size:20px;display:flex;align-items:center;justify-content:space-between}
  h2{margin:0 0 10px;font-size:15px;color:var(--muted);text-transform:uppercase;letter-spacing:.04em}
  .badge{font-size:12px;padding:3px 8px;border-radius:99px;background:#243044;color:#93c5fd}
  .grid{display:grid;grid-template-columns:1fr 1fr;gap:8px}
  .stat{background:#14181f;padding:8px 10px;border-radius:8px;border:1px solid var(--bd)}
  .stat .k{font-size:11px;color:var(--muted)}
  .stat .v{font-size:15px;font-weight:600;margin-top:2px;word-break:break-all}
  label{display:block;font-size:13px;color:var(--muted);margin:10px 0 4px}
  input,select{width:100%;padding:10px;border-radius:8px;border:1px solid var(--bd);background:#14181f;color:var(--fg);font-size:15px}
  .row{display:flex;gap:8px;align-items:center}
  button{cursor:pointer;border:0;border-radius:8px;padding:11px 14px;font-size:14px;font-weight:600;color:#fff;background:var(--acc)}
  button.sec{background:#2d333b}
  button.warn{background:var(--err)}
  button:disabled{opacity:.5}
  .logs{background:#0d1014;border:1px solid var(--bd);border-radius:8px;padding:10px;height:220px;overflow-y:auto;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:12px;line-height:1.45;white-space:pre-wrap}
  .msg{margin-top:8px;font-size:13px;color:var(--ok)}
  a.btn{display:block;text-align:center;text-decoration:none;padding:11px 14px;border-radius:8px;background:#2d333b;color:#e6edf3;font-size:14px;font-weight:600}
</style>
</head>
<body>
<div class="wrap">
  <div class="card">
    <h1>artnet2dmx <span class="badge" id="mode">...</span></h1>
    <div class="grid">
      <div class="stat"><div class="k">IP Address</div><div class="v" id="ip">-</div></div>
      <div class="stat"><div class="k">Universe / Port</div><div class="v" id="uniPort">-</div></div>
      <div class="stat"><div class="k">Art-Net (Poll / DMX)</div><div class="v" id="artnet">0 / 0</div></div>
      <div class="stat"><div class="k">DMX Frames / Wi-Fi</div><div class="v" id="dmx">0</div></div>
    </div>
  </div>

  <div class="card">
    <h2>Configuration</h2>
    <form id="cfgForm">
      <label>Wi-Fi Network (SSID)</label>
      <div class="row">
        <input id="wifiSsid" name="wifiSsid" placeholder="Concert Wi-Fi SSID" maxlength="32">
        <button type="button" class="sec" onclick="scanWifi()" id="scanBtn">Scan</button>
      </div>
      <select id="scanList" style="display:none;margin-top:6px" onchange="if(this.value)document.getElementById('wifiSsid').value=this.value"></select>

      <label>Wi-Fi Password</label>
      <input id="wifiPass" name="wifiPass" type="password" placeholder="Leave blank to keep existing" maxlength="64">

      <div class="grid">
        <div>
          <label>Art-Net Universe (0-32767)</label>
          <input id="universe" name="universe" type="number" min="0" max="32767" value="0">
        </div>
        <div>
          <label>DMX Output Port</label>
          <select id="outputPort" name="outputPort">
            <option value="uart1">UART1 (GPIO2 / D4 - keeps USB logs)</option>
            <option value="uart0">UART0 (GPIO1 / TX - disables USB logs)</option>
          </select>
        </div>
      </div>

      <div class="grid">
        <div>
          <label>Node Short Name</label>
          <input id="nodeName" name="nodeName" maxlength="17" value="artnet2dmx-esp">
        </div>
        <div>
          <label>Frame Rate (1-30 Hz)</label>
          <input id="fps" name="fps" type="number" min="1" max="30" value="30">
        </div>
      </div>

      <div class="grid">
        <div>
          <label>Signal Loss Behavior</label>
          <select id="timeoutBehavior" name="timeoutBehavior">
            <option value="hold">Hold last frame</option>
            <option value="zero">Zero (blackout)</option>
          </select>
        </div>
        <div>
          <label>Timeout (ms, 0=disabled)</label>
          <input id="timeoutMs" name="timeoutMs" type="number" min="0" max="60000" value="2000">
        </div>
      </div>

      <div class="row" style="margin-top:14px">
        <button type="submit" style="flex:1">Save &amp; Reboot</button>
        <button type="button" class="warn" onclick="resetWifi()">Reset Wi-Fi</button>
      </div>
      <div class="row" style="margin-top:8px">
        <a href="/update" class="btn" style="flex:1">Firmware Update (OTA)</a>
      </div>
      <div class="msg" id="saveMsg"></div>
    </form>
  </div>

  <div class="card">
    <h2 style="display:flex;justify-content:space-between;align-items:center">
      <span>Live Logs</span>
      <button type="button" class="sec" style="padding:4px 10px;font-size:12px" onclick="toggleLogs()" id="pauseBtn">Pause</button>
    </h2>
    <div class="logs" id="logs">Loading...</div>
  </div>
</div>

<script>
let paused = false;
let lastSeq = -1;

async function loadStatus() {
  try {
    const r = await fetch('/api/status');
    const d = await r.json();
    document.getElementById('mode').textContent = d.mode;
    document.getElementById('ip').textContent = d.ip;
    document.getElementById('uniPort').textContent = 'U' + d.config.universe + ' / ' + d.config.outputPort;
    document.getElementById('artnet').textContent = d.poll + ' / ' + d.dmx;
    document.getElementById('dmx').textContent = d.frames + ' (' + d.rssi + ' dBm)';
    if (!document.activeElement || document.activeElement.tagName !== 'INPUT') {
      if (!window._cfgLoaded) {
        document.getElementById('wifiSsid').value = d.config.wifiSsid || '';
        document.getElementById('universe').value = d.config.universe;
        document.getElementById('outputPort').value = d.config.outputPort;
        document.getElementById('nodeName').value = d.config.nodeName;
        document.getElementById('fps').value = d.config.fps;
        document.getElementById('timeoutBehavior').value = d.config.timeoutBehavior;
        document.getElementById('timeoutMs').value = d.config.timeoutMs;
        window._cfgLoaded = true;
      }
    }
  } catch (e) {}
}

async function loadLogs() {
  if (paused) return;
  try {
    const r = await fetch('/api/logs');
    const d = await r.json();
    if (d.seq !== lastSeq) {
      lastSeq = d.seq;
      const el = document.getElementById('logs');
      el.textContent = d.lines.join('\n');
      el.scrollTop = el.scrollHeight;
    }
  } catch (e) {}
}

function toggleLogs() {
  paused = !paused;
  document.getElementById('pauseBtn').textContent = paused ? 'Resume' : 'Pause';
}

async function scanWifi() {
  const btn = document.getElementById('scanBtn');
  btn.disabled = true;
  btn.textContent = '...';
  try {
    const r = await fetch('/api/scan');
    const nets = await r.json();
    const sel = document.getElementById('scanList');
    sel.innerHTML = '<option value="">-- Select a Wi-Fi network --</option>';
    nets.forEach(n => {
      const opt = document.createElement('option');
      opt.value = n.ssid;
      opt.textContent = n.ssid + ' (' + n.rssi + ' dBm)';
      sel.appendChild(opt);
    });
    sel.style.display = 'block';
  } catch (e) {}
  btn.disabled = false;
  btn.textContent = 'Scan';
}

document.getElementById('cfgForm').addEventListener('submit', async (ev) => {
  ev.preventDefault();
  const body = new URLSearchParams(new FormData(ev.target));
  const msg = document.getElementById('saveMsg');
  msg.textContent = 'Saving and rebooting...';
  try {
    await fetch('/api/config', { method: 'POST', body });
    msg.textContent = 'Saved! Device is rebooting...';
  } catch (e) {
    msg.textContent = 'Error saving config.';
  }
});

async function resetWifi() {
  if (!confirm('Clear Wi-Fi credentials and reboot into Captive Portal mode?')) return;
  await fetch('/api/reset-wifi', { method: 'POST' });
  document.getElementById('saveMsg').textContent = 'Wi-Fi cleared. Connect to ArtNet2DMX-Setup.';
}

loadStatus();
loadLogs();
setInterval(loadStatus, 2000);
setInterval(loadLogs, 1500);
</script>
</body>
</html>)rawliteral";

const char UPDATE_HTML[] PROGMEM = R"rawliteral(<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1">
<title>Firmware Update - artnet2dmx</title>
<style>
  :root{--bg:#111418;--card:#1b2028;--fg:#e6edf3;--muted:#8b949e;--acc:#3b82f6;--ok:#22c55e;--warn:#f59e0b;--err:#ef4444;--bd:#2d333b}
  *{box-sizing:border-box}
  body{margin:0;padding:14px;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;background:var(--bg);color:var(--fg);font-size:15px}
  .wrap{max-width:640px;margin:0 auto;display:grid;gap:14px}
  .card{background:var(--card);border:1px solid var(--bd);border-radius:10px;padding:14px}
  h1{margin:0 0 6px;font-size:20px;display:flex;align-items:center;justify-content:space-between}
  h2{margin:0 0 10px;font-size:15px;color:var(--muted);text-transform:uppercase;letter-spacing:.04em}
  label{display:block;font-size:13px;color:var(--muted);margin:10px 0 4px}
  input[type="file"]{width:100%;padding:10px;border-radius:8px;border:1px solid var(--bd);background:#14181f;color:var(--fg);font-size:15px}
  .row{display:flex;gap:8px;align-items:center;margin-top:14px}
  button{cursor:pointer;border:0;border-radius:8px;padding:11px 14px;font-size:14px;font-weight:600;color:#fff;background:var(--acc)}
  button.sec{background:#2d333b}
  button:disabled{opacity:.5}
  .msg{margin-top:10px;font-size:13px;color:var(--warn)}
  a.btn{display:block;text-align:center;text-decoration:none;padding:11px 14px;border-radius:8px;background:#2d333b;color:#e6edf3;font-size:14px;font-weight:600}
</style>
</head>
<body>
<div class="wrap">
  <div class="card">
    <h1>Firmware Update (OTA)</h1>
    <p style="color:var(--muted);font-size:13px;margin-top:4px">
      Select the compiled <code>firmware.bin</code> file from PlatformIO build output and upload it wirelessly.
    </p>
    <form method="POST" action="/update" enctype="multipart/form-data" id="upForm" onsubmit="return startUpload()">
      <label>Firmware Bin File</label>
      <input type="file" name="update" accept=".bin" required id="fileInput">
      
      <div class="row">
        <button type="submit" style="flex:1" id="upBtn">Update Firmware</button>
        <a href="/" class="btn sec" style="flex:1">Back to Status</a>
      </div>
      <div class="msg" id="upMsg"></div>
    </form>
  </div>
</div>

<script>
function startUpload() {
  const btn = document.getElementById('upBtn');
  const msg = document.getElementById('upMsg');
  btn.disabled = true;
  btn.textContent = 'Uploading... Please wait (do not power off)';
  msg.textContent = 'Flashing firmware... Device will reboot automatically in ~30 seconds.';
  return true;
}
</script>
</body>
</html>)rawliteral";
