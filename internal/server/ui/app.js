let currentState = null;
let currentConfig = null;
let latestReleaseInfo = null;
let activeChartTab = 'price';
let activeAssetClass = '';
let evtSource = null;
let lastFrameAt = 0;

// TradingView Lightweight Charts instances & overlays
let tvLiveChart = null;
let tvMidSeries = null;
let tvBidSeries = null;
let tvAskSeries = null;
let tvEntryLine = null;
let tvTPLine = null;
let tvSLLine = null;
let tvTrailLine = null;
let tvEquityChart = null;
let tvEquitySeries = null;
let tvFullLoadedSymbol = '';

function $(id) { return document.getElementById(id); }

function fmtUSD(v, signed = false, dec = 2) {
  const n = Number(v || 0);
  const abs = Math.abs(n).toFixed(dec);
  if (signed) return (n >= 0 ? '+$' : '-$') + abs;
  return (n < 0 ? '-$' : '$') + abs;
}

function fmtPx(v) {
  const n = Number(v || 0);
  if (n <= 0) return '--';
  return '$' + n.toFixed(4);
}

function fmtVol(v) {
  const n = Number(v || 0);
  if (n >= 1e9) return '$' + (n / 1e9).toFixed(2) + 'B';
  if (n >= 1e6) return '$' + (n / 1e6).toFixed(1) + 'M';
  if (n >= 1e3) return '$' + (n / 1e3).toFixed(0) + 'K';
  return '$' + n.toFixed(0);
}

function fmtTime(iso) {
  if (!iso) return '--';
  const d = new Date(iso);
  return d.toLocaleTimeString([], { hour12: false });
}

function fmtCountdown(sec) {
  const s = Math.max(0, Math.ceil(sec));
  const m = Math.floor(s / 60);
  const r = s % 60;
  return String(m).padStart(2, '0') + ':' + String(r).padStart(2, '0');
}

function showToast(msg, isErr = false) {
  const t = $('toast');
  t.textContent = msg;
  t.style.borderColor = isErr ? '#ef4444' : '#10b981';
  t.classList.remove('hidden');
  clearTimeout(window._toastTimer);
  window._toastTimer = setTimeout(() => t.classList.add('hidden'), 3800);
}

async function api(path, opts = {}) {
  const res = await fetch(path, {
    headers: { 'Content-Type': 'application/json' },
    ...opts,
  });
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error || ('HTTP ' + res.status));
  return data;
}

function connectStream() {
  if (evtSource) evtSource.close();
  evtSource = new EventSource('/api/stream');
  evtSource.onmessage = (ev) => {
    try {
      lastFrameAt = Date.now();
      currentState = JSON.parse(ev.data);
      renderState(currentState);
    } catch (e) { console.error(e); }
  };
  evtSource.onerror = () => {
    setTimeout(connectStream, 2500);
  };
}

// Resilient polling fallback in case SSE is delayed/buffered on Windows
setInterval(async () => {
  if (Date.now() - lastFrameAt > 3000) {
    try {
      const s = await api('/api/state');
      lastFrameAt = Date.now();
      currentState = s;
      renderState(s);
    } catch (_) {
      $('hbDot').classList.add('stale');
    }
  }
}, 2500);

// Smooth 250ms live countdown timer for open trade auto-close!
setInterval(() => {
  updateLiveCountdowns();
}, 250);

function getActivePosition(s) {
  if (!s) return null;
  const positions = s.open_positions || [];
  return positions.find(p => p.ticker === s.active_ticker) || positions[0] || null;
}

function computePosTargets(s, pos) {
  const tpBps = Number(s?.take_profit_bps || 35);
  const slBps = Number(s?.stop_loss_bps || 22);
  const trailBps = Number(s?.trailing_stop_bps || 15);
  const ep = Number(pos.entry_price || 0);
  if (pos.side === 'LONG') {
    const tp = ep * (1 + tpBps / 10000);
    const sl = ep * (1 - slBps / 10000);
    let trail = 0;
    if (trailBps > 0 && (pos.best_favorable_bps || 0) >= trailBps + 5) {
      trail = ep * (1 + (pos.best_favorable_bps - trailBps) / 10000);
    }
    return { tp, sl, trail, tpBps, slBps };
  } else {
    const tp = ep * (1 - tpBps / 10000);
    const sl = ep * (1 + slBps / 10000);
    let trail = 0;
    if (trailBps > 0 && (pos.best_favorable_bps || 0) >= trailBps + 5) {
      trail = ep * (1 - (pos.best_favorable_bps - trailBps) / 10000);
    }
    return { tp, sl, trail, tpBps, slBps };
  }
}

function updateLiveCountdowns() {
  const s = currentState;
  const pos = getActivePosition(s);
  const topPill = $('topCountdownPill');

  if (!pos || !s || !s.max_hold_seconds) {
    topPill.classList.add('hidden');
    return;
  }

  const maxSec = Number(s.max_hold_seconds || 180);
  const elapsedSec = Math.max(0, (Date.now() - new Date(pos.opened_at).getTime()) / 1000);
  const remSec = Math.max(0, maxSec - elapsedSec);
  const pct = Math.max(0, Math.min(100, (remSec / maxSec) * 100));
  const formatted = fmtCountdown(remSec);
  const urgency = remSec <= 10 ? 'urgent' : remSec <= 30 ? 'warn' : '';

  topPill.classList.remove('hidden', 'warn', 'urgent');
  if (urgency) topPill.classList.add(urgency);
  const expiredLabel = s.running ? 'CLOSING NOW' : 'TIME UP (PAUSED)';
  $('topCountdownVal').textContent = remSec <= 0 ? (s.running ? 'CLOSING...' : 'PAUSED') : formatted;

  const cardVal = $('posTimerVal');
  const cardBar = $('posTimerBar');
  const cardElapsed = $('posElapsedVal');
  if (cardVal) cardVal.textContent = remSec <= 0 ? expiredLabel : formatted + ' left';
  if (cardElapsed) cardElapsed.textContent = `Held ${Math.floor(elapsedSec)}s / ${maxSec}s`;
  if (cardBar) {
    cardBar.style.width = pct.toFixed(1) + '%';
    cardBar.className = 'timer-bar-fill ' + urgency;
  }
}

function renderState(s) {
  if (!s) return;
  if (currentConfig && s.active_ticker) currentConfig.active_ticker = s.active_ticker;

  // Heartbeat Strip
  $('hbDot').classList.remove('stale');
  $('hbTick').textContent = `Tick #${s.tick_seq || 0}`;
  $('hbTime').textContent = fmtTime(s.updated_at);
  $('hbPipeline').textContent = s.pipeline_note || s.bot_status || 'Connected';
  const hbErr = $('hbError');
  if (s.last_poll_error) {
    hbErr.textContent = 'Feed Error: ' + s.last_poll_error;
    hbErr.classList.remove('hidden');
  } else {
    hbErr.classList.add('hidden');
  }

  // Top Badges
  const mb = $('modeBadge');
  mb.textContent = s.mode;
  mb.className = 'badge ' + (s.mode === 'LIVE' ? 'badge-live' : s.mode === 'DEMO' ? 'badge-demo' : 'badge-paper');

  const sb = $('statusBadge');
  sb.textContent = s.running ? 'TRADING' : (s.halted_reason ? 'HALTED' : 'LIVE FEED');
  sb.className = 'badge ' + (s.running ? 'badge-running' : (s.halted_reason ? 'badge-err' : 'badge-paper'));

  $('btnStart').classList.toggle('hidden', s.running);
  $('btnStop').classList.toggle('hidden', !s.running);

  $('activeTicker').textContent = s.active_ticker || 'No Perp';
  if (s.market) {
    const lev = s.market.leverage_estimate ? s.market.leverage_estimate.toFixed(1) + 'x' : '--';
    $('assetMeta').textContent = `${s.market.asset_class || ''} • ${lev} max`;
  } else {
    $('assetMeta').textContent = '--';
  }

  // KPI Strip
  const st = s.stats || {};
  $('kpiEquity').textContent = fmtUSD(st.current_equity_usd, false, 2);
  $('kpiCash').textContent = `Free Cash: ${fmtUSD(st.available_cash_usd)} | Start: ${fmtUSD(st.starting_bankroll_usd)}`;

  const realEl = $('kpiRealized');
  realEl.textContent = fmtUSD(st.realized_net_pnl_usd, true, 4);
  realEl.className = 'kpi-value mono ' + (st.realized_net_pnl_usd > 0 ? 'pos' : st.realized_net_pnl_usd < 0 ? 'neg' : '');
  $('kpiROI').textContent = `ROI: ${(st.roi_pct || 0).toFixed(2)}% | Today: ${fmtUSD(st.daily_net_pnl_usd, true, 3)}`;

  const unEl = $('kpiUnrealized');
  unEl.textContent = fmtUSD(st.unrealized_pnl_usd, true, 4);
  unEl.className = 'kpi-value mono ' + (st.unrealized_pnl_usd > 0 ? 'pos' : st.unrealized_pnl_usd < 0 ? 'neg' : '');
  $('kpiMargin').textContent = `Margin: ${fmtUSD(st.margin_used_usd)} | Notional: ${fmtUSD(st.open_notional_usd)}`;

  $('kpiWinLoss').innerHTML = `<span class="pos">${st.wins || 0}W</span> - <span class="neg">${st.losses || 0}L</span>` + (st.breakevens ? ` <span class="muted small">(${st.breakevens}BE)</span>` : '');
  $('kpiWinRate').textContent = `Win Rate: ${(st.win_rate_pct || 0).toFixed(1)}% | Streak: ${st.current_streak || 0}`;

  $('kpiPF').textContent = (st.profit_factor || 0).toFixed(2);
  $('kpiAvgWL').textContent = `Avg W: ${fmtUSD(st.avg_win_usd, false, 3)} | L: ${fmtUSD(st.avg_loss_usd, false, 3)}`;

  $('kpiFees').textContent = fmtUSD(st.total_fees_usd, false, 4);
  $('kpiDD').textContent = `Max Drawdown: ${fmtUSD(st.max_drawdown_usd, false, 3)}`;

  // Market header & microstructure
  const ms = s.microstructure || {};
  if (s.market) {
    $('marketTitle').textContent = `${s.market.ticker} — ${s.market.title || s.market.underlying_ticker} (${s.market.asset_class})`;
    $('marketMeta').textContent = `Bid: ${fmtPx(ms.best_bid)} | Ask: ${fmtPx(ms.best_ask)} | Spread: ${(ms.spread_bps || 0).toFixed(1)} bps | Ref: ${fmtPx(ms.reference_price)} | 24h Vol: ${fmtVol(s.market.volume_24h_notional_value_dollars)}`;
  }

  setColoredMetric('qOBI', ms.obi, v => (v >= 0 ? '+' : '') + v.toFixed(2));
  setColoredMetric('qTape', ms.tape_delta, v => (v >= 0 ? '+' : '') + v.toFixed(2));
  setColoredMetric('qBasis', -(ms.basis_bps || 0), () => ((ms.basis_bps || 0) >= 0 ? '+' : '') + (ms.basis_bps || 0).toFixed(1) + ' bps');
  $('qRSI').textContent = (ms.rsi_14 || 50).toFixed(1);
  $('qFees').textContent = `${(ms.maker_rt_fee_bps || 0).toFixed(0)} / ${(ms.taker_rt_fee_bps || 0).toFixed(0)} bps`;

  const qs = s.last_quant_signal || {};
  const qSigEl = $('qSignal');
  qSigEl.textContent = `${qs.action || 'HOLD'} (${(qs.score || 0) >= 0 ? '+' : ''}${(qs.score || 0).toFixed(2)})`;
  qSigEl.className = 'q-val mono ' + (qs.action === 'LONG' ? 'pos' : qs.action === 'SHORT' ? 'neg' : 'muted');
  $('qReason').textContent = qs.reason || 'Streaming live Kalshi Perps orderbook...';

  renderPosition(s);
  renderOrderbook(s.orderbook);
  renderOllama(s);
  renderClosedTrades(s.recent_closed_trades || []);
  renderExecutions(s.recent_executions || []);
  renderTape(s.recent_trades || []);
  renderLogs(s.logs || []);
  updateCharts(s);
  updateLiveCountdowns();
  if (s.max_hold_seconds) highlightHoldChip(s.max_hold_seconds);
}

function setColoredMetric(id, val, fmt) {
  const el = $(id);
  const v = Number(val || 0);
  el.textContent = fmt(v);
  el.className = 'q-val mono ' + (v > 0.15 ? 'pos' : v < -0.15 ? 'neg' : '');
}

function renderPosition(s) {
  const activePos = getActivePosition(s);
  const badge = $('posBadge');
  const box = $('positionBox');

  if (!activePos) {
    badge.textContent = 'FLAT';
    badge.className = 'badge badge-idle';
    box.innerHTML = '<div class="empty-msg">No open Perps position.</div>';
  } else {
    badge.textContent = `${activePos.ticker} • ${activePos.side} ${activePos.qty.toFixed(2)} (${activePos.leverage.toFixed(1)}x)`;
    badge.className = 'badge ' + (activePos.side === 'LONG' ? 'badge-running' : 'badge-live');
    const targets = computePosTargets(s, activePos);
    const pnlCls = activePos.unrealized_pnl_usd >= 0 ? 'pos' : 'neg';
    const diffBanner = (s.active_ticker && activePos.ticker !== s.active_ticker)
      ? `<div class="small" style="margin-bottom:6px;display:flex;justify-content:space-between;align-items:center;padding:4px 7px;background:rgba(59,130,246,0.12);border:1px solid rgba(59,130,246,0.35);border-radius:5px;">
           <span class="mono">Open on <strong>${escapeHTML(activePos.ticker)}</strong></span>
           <button class="chip chip-accent" onclick="selectInstrument('${escapeHTML(activePos.ticker)}')">View Chart</button>
         </div>`
      : '';
    box.innerHTML = `
      ${diffBanner}
      <div class="timer-card">
        <div class="timer-top mono">
          <span>⏱ Auto-Close (${escapeHTML(activePos.ticker)})</span>
          <strong id="posTimerVal">--:--</strong>
        </div>
        <div class="timer-bar-bg"><div id="posTimerBar" class="timer-bar-fill" style="width:100%"></div></div>
        <div class="small muted mono" style="display:flex;justify-content:space-between;margin-top:4px;">
          <span id="posElapsedVal">Held 0s</span>
          <span>TP +${targets.tpBps} / SL -${targets.slBps} bps</span>
        </div>
      </div>
      <div class="pos-grid mono">
        <div class="pos-kv"><div class="pos-k">Entry → Mark</div><div class="pos-v small">${fmtPx(activePos.entry_price)} → ${fmtPx(activePos.current_mark_price)}</div></div>
        <div class="pos-kv"><div class="pos-k">Unrealized P&L</div><div class="pos-v ${pnlCls}">${fmtUSD(activePos.unrealized_pnl_usd, true, 4)} (${(activePos.unrealized_bps||0)>=0?'+':''}${(activePos.unrealized_bps||0).toFixed(1)} bps)</div></div>
        <div class="pos-kv"><div class="pos-k">TP Target</div><div class="pos-v pos">${fmtPx(targets.tp)}</div></div>
        <div class="pos-kv"><div class="pos-k">Stop Loss</div><div class="pos-v neg">${fmtPx(targets.sl)}</div></div>
        <div class="pos-kv"><div class="pos-k">Size / Notional</div><div class="pos-v small">${activePos.qty.toFixed(2)} (${fmtUSD(activePos.notional_usd)})</div></div>
        <div class="pos-kv"><div class="pos-k">Margin / Peak</div><div class="pos-v small">${fmtUSD(activePos.margin_used_usd)} • +${(activePos.best_favorable_bps||0).toFixed(1)} bps</div></div>
      </div>
    `;
  }

  const pend = s.pending_orders || [];
  const pBox = $('pendingOrdersBox');
  if (pend.length === 0) {
    pBox.classList.add('hidden');
  } else {
    pBox.classList.remove('hidden');
    pBox.innerHTML = '<strong>Resting Maker Orders:</strong> ' + pend.map(o =>
      `<span class="mono">${o.side} ${o.qty.toFixed(2)} @ ${fmtPx(o.price)}</span>`
    ).join(' | ');
  }
}

function renderOrderbook(ob) {
  if (!ob) return;
  $('spreadLabel').textContent = `Spread: ${(ob.spread_bps || 0).toFixed(1)} bps`;
  $('obMid').textContent = `MID: ${fmtPx(ob.mid_price)}  (${fmtPx(ob.best_bid)} / ${fmtPx(ob.best_ask)})`;

  const asks = (ob.asks || []).slice(0, 7).reverse();
  const bids = (ob.bids || []).slice(0, 7);
  const maxQty = Math.max(1, ...asks.map(a => a.qty), ...bids.map(b => b.qty));

  $('obAsks').innerHTML = asks.map(a => {
    const pct = Math.min(100, (a.qty / maxQty) * 100);
    return `<div class="ob-row ob-ask mono"><div class="ob-bar" style="width:${pct}%"></div><span class="ob-px">${fmtPx(a.price)}</span><span>${a.qty.toFixed(2)}</span></div>`;
  }).join('') || '<div class="empty-msg">No asks</div>';

  $('obBids').innerHTML = bids.map(b => {
    const pct = Math.min(100, (b.qty / maxQty) * 100);
    return `<div class="ob-row ob-bid mono"><div class="ob-bar" style="width:${pct}%"></div><span class="ob-px">${fmtPx(b.price)}</span><span>${b.qty.toFixed(2)}</span></div>`;
  }).join('') || '<div class="empty-msg">No bids</div>';
}

function renderOllama(s) {
  const ob = $('ollamaBadge');
  ob.textContent = s.ollama_connected ? 'CONNECTED' : 'OFFLINE';
  ob.className = 'badge ' + (s.ollama_connected ? 'badge-running' : 'badge-warn');
  $('aiThinkingBanner').classList.toggle('hidden', !s.ai_thinking);

  const errBox = $('ollamaErrBox');
  if (s.last_ollama_error) {
    errBox.textContent = '⚠ Ollama: ' + s.last_ollama_error;
    errBox.classList.remove('hidden');
  } else {
    errBox.classList.add('hidden');
  }

  const sel = $('quickModelSelect');
  if (s.ollama_models && s.ollama_models.length > 0) {
    const curVal = s.active_ollama_model || currentConfig?.ollama_model || sel.value;
    const opts = s.ollama_models.map(m => `<option value="${m.name}" ${m.name === curVal ? 'selected' : ''}>${m.name}</option>`).join('');
    if (sel.dataset.sig !== opts) {
      sel.innerHTML = opts;
      sel.dataset.sig = opts;
    }
    if (curVal) sel.value = curVal;
  } else if (s.active_ollama_model) {
    if (!sel.dataset.sig) {
      sel.innerHTML = `<option value="${s.active_ollama_model}">${s.active_ollama_model} (not verified)</option>`;
    }
  }
  if (s.strategy_mode) $('quickStrategySelect').value = s.strategy_mode;
  if (s.signal_threshold) {
    const th = Number(s.signal_threshold);
    const closest = th <= 0.12 ? '0.10' : th >= 0.19 ? '0.22' : '0.14';
    $('quickSensitivity').value = closest;
  }

  const card = $('lastAICard');
  if (s.last_ai_decision) {
    const d = s.last_ai_decision;
    const actCls = d.action === 'LONG' ? 'pos' : d.action === 'SHORT' ? 'neg' : d.action === 'EXIT' ? 'badge-warn' : 'muted';
    card.innerHTML = `
      <div class="ai-card-top">
        <span class="ai-action mono ${actCls}">${d.action} (${(d.confidence*100).toFixed(0)}%)</span>
        <span class="small muted mono">${d.entry_style} • ${d.latency_ms}ms</span>
      </div>
      <div class="ai-reason">${escapeHTML(d.reasoning || '')}</div>
      <div class="small muted mono" style="margin-top:4px">${d.model} @ ${fmtTime(d.timestamp)}</div>
    `;
  }

  const hist = s.ai_decision_history || [];
  $('aiHistoryList').innerHTML = hist.slice(1, 15).map(d => `
    <div class="ai-hist-item">
      <div style="display:flex;justify-content:space-between" class="mono">
        <strong>${d.action} (${(d.confidence*100).toFixed(0)}%)</strong>
        <span class="muted">${fmtTime(d.timestamp)}</span>
      </div>
      <div class="muted">${escapeHTML(d.reasoning || '')}</div>
    </div>
  `).join('') || '<div class="empty-msg small">History appears here as Ollama evaluates live books.</div>';
}

function renderClosedTrades(trades) {
  $('cntClosed').textContent = trades.length;
  const tb = $('closedTradesBody');
  if (!trades.length) {
    tb.innerHTML = '<tr><td colspan="11" class="empty-msg">No closed trades yet. Click Start Bot or test a manual paper scalp!</td></tr>';
    return;
  }
  tb.innerHTML = trades.map(t => {
    const rc = t.result === 'WIN' ? 'res-win' : t.result === 'LOSS' ? 'res-loss' : 'res-be';
    const pc = t.net_pnl_usd > 0 ? 'pos' : t.net_pnl_usd < 0 ? 'neg' : '';
    return `<tr class="mono">
      <td class="${rc}">${t.result}</td>
      <td>${t.ticker}</td>
      <td class="${t.side==='LONG'?'pos':'neg'}">${t.side}</td>
      <td>${Number(t.qty).toFixed(2)}</td>
      <td>${fmtPx(t.entry_price)} → ${fmtPx(t.exit_price)}</td>
      <td class="${t.move_bps>=0?'pos':'neg'}">${t.move_bps>=0?'+':''}${Number(t.move_bps||0).toFixed(1)} bps</td>
      <td>${Number(t.hold_seconds||0).toFixed(0)}s</td>
      <td>${fmtUSD(t.gross_pnl_usd, true, 4)}</td>
      <td class="muted">${fmtUSD(t.total_fees_usd, false, 4)}</td>
      <td class="${pc} bold">${fmtUSD(t.net_pnl_usd, true, 4)}</td>
      <td class="muted" style="font-family:inherit">${escapeHTML(t.exit_reason || '')}</td>
    </tr>`;
  }).join('');
}

function renderExecutions(execs) {
  $('cntExec').textContent = execs.length;
  const tb = $('executionsBody');
  if (!execs.length) {
    tb.innerHTML = '<tr><td colspan="11" class="empty-msg">No executions yet.</td></tr>';
    return;
  }
  tb.innerHTML = execs.map(e => `<tr class="mono">
    <td>${fmtTime(e.timestamp)}</td>
    <td>${e.mode}</td>
    <td>${e.action}</td>
    <td>${e.ticker}</td>
    <td class="${e.side==='LONG'?'pos':'neg'}">${e.side}</td>
    <td>${e.style}</td>
    <td>${Number(e.qty).toFixed(2)}</td>
    <td>${fmtPx(e.price)}</td>
    <td>${fmtUSD(e.notional_usd)}</td>
    <td>${fmtUSD(e.fee_usd, false, 4)}</td>
    <td class="muted" style="font-family:inherit">${escapeHTML(e.trigger_reason || e.ai_reason || '')}</td>
  </tr>`).join('');
}

function renderTape(trades) {
  const tb = $('tapeBody');
  if (!trades.length) {
    tb.innerHTML = '<tr><td colspan="4" class="empty-msg">No recent public Perps trades.</td></tr>';
    return;
  }
  tb.innerHTML = trades.slice(0, 25).map(t => {
    const isBuy = (t.taker_side || '').toLowerCase() === 'bid';
    return `<tr class="mono">
      <td>${fmtTime(t.created_time)}</td>
      <td class="${isBuy?'pos':'neg'} bold">${isBuy ? 'BUY (BID)' : 'SELL (ASK)'}</td>
      <td>$${Number(t.price || 0).toFixed(4)}</td>
      <td>${Number(t.count || 0).toFixed(2)}</td>
    </tr>`;
  }).join('');
}

function renderLogs(logs) {
  $('logsContainer').innerHTML = logs.slice(0, 80).map(l =>
    `<div class="log-line log-${l.level}"><span class="muted">[${fmtTime(l.ts)}]</span> <strong>[${l.level}]</strong> ${escapeHTML(l.message)}</div>`
  ).join('');
}

// --- TradingView Lightweight Charts + Live Position Overlays ---
function initTVCharts() {
  if (typeof LightweightCharts === 'undefined') return;

  const liveEl = $('tvLiveContainer');
  if (liveEl && !tvLiveChart) {
    tvLiveChart = LightweightCharts.createChart(liveEl, {
      layout: { background: { color: '#0d1320' }, textColor: '#94a3b8' },
      grid: { vertLines: { color: 'rgba(36,48,71,0.45)' }, horzLines: { color: 'rgba(36,48,71,0.45)' } },
      crosshair: { mode: LightweightCharts.CrosshairMode.Normal },
      rightPriceScale: { borderColor: '#243047', scaleMargins: { top: 0.15, bottom: 0.15 } },
      timeScale: { borderColor: '#243047', timeVisible: true, secondsVisible: true },
      localization: { priceFormatter: p => '$' + Number(p).toFixed(4) },
    });
    tvMidSeries = tvLiveChart.addAreaSeries({
      lineColor: '#3b82f6',
      topColor: 'rgba(59, 130, 246, 0.25)',
      bottomColor: 'rgba(59, 130, 246, 0.01)',
      lineWidth: 2,
      priceFormat: { type: 'price', precision: 4, minMove: 0.0001 },
    });
    tvBidSeries = tvLiveChart.addLineSeries({
      color: 'rgba(16, 185, 129, 0.5)', lineWidth: 1, lastValueVisible: false, priceLineVisible: false,
    });
    tvAskSeries = tvLiveChart.addLineSeries({
      color: 'rgba(239, 68, 68, 0.5)', lineWidth: 1, lastValueVisible: false, priceLineVisible: false,
    });
  }

  const eqEl = $('tvEquityContainer');
  if (eqEl && !tvEquityChart) {
    tvEquityChart = LightweightCharts.createChart(eqEl, {
      layout: { background: { color: '#0d1320' }, textColor: '#94a3b8' },
      grid: { vertLines: { color: 'rgba(36,48,71,0.45)' }, horzLines: { color: 'rgba(36,48,71,0.45)' } },
      rightPriceScale: { borderColor: '#243047' },
      timeScale: { borderColor: '#243047', timeVisible: true, secondsVisible: true },
      localization: { priceFormatter: p => '$' + Number(p).toFixed(2) },
    });
    tvEquitySeries = tvEquityChart.addAreaSeries({
      lineColor: '#10b981',
      topColor: 'rgba(16, 185, 129, 0.28)',
      bottomColor: 'rgba(16, 185, 129, 0.01)',
      lineWidth: 2,
    });
  }
}

function dedupeTimedPoints(arr) {
  const map = new Map();
  for (const pt of arr) {
    map.set(pt.time, pt.value);
  }
  return Array.from(map.entries())
    .sort((a, b) => a[0] - b[0])
    .map(([time, value]) => ({ time, value }));
}

function clearPositionLines() {
  if (!tvMidSeries) return;
  if (tvEntryLine) { tvMidSeries.removePriceLine(tvEntryLine); tvEntryLine = null; }
  if (tvTPLine) { tvMidSeries.removePriceLine(tvTPLine); tvTPLine = null; }
  if (tvSLLine) { tvMidSeries.removePriceLine(tvSLLine); tvSLLine = null; }
  if (tvTrailLine) { tvMidSeries.removePriceLine(tvTrailLine); tvTrailLine = null; }
}

function updateCharts(s) {
  initTVCharts();
  if (!tvLiveChart || !tvMidSeries) return;

  // 1. Live Kalshi Perps Price + Position Overlays
  const ticks = s.price_ticks || [];
  if (ticks.length > 0) {
    const midPts = dedupeTimedPoints(ticks.filter(t => t.mid > 0).map(t => ({
      time: Math.floor(new Date(t.ts).getTime() / 1000), value: t.mid
    })));
    const bidPts = dedupeTimedPoints(ticks.filter(t => t.bid > 0).map(t => ({
      time: Math.floor(new Date(t.ts).getTime() / 1000), value: t.bid
    })));
    const askPts = dedupeTimedPoints(ticks.filter(t => t.ask > 0).map(t => ({
      time: Math.floor(new Date(t.ts).getTime() / 1000), value: t.ask
    })));

    if (midPts.length) tvMidSeries.setData(midPts);
    if (bidPts.length) tvBidSeries.setData(bidPts);
    if (askPts.length) tvAskSeries.setData(askPts);

    // Plot execution markers on chart timeline
    const execs = (s.recent_executions || []).filter(e => e.ticker === s.active_ticker);
    if (midPts.length > 0) {
      const minT = midPts[0].time;
      const markers = execs
        .map(e => {
          const ts = Math.floor(new Date(e.timestamp).getTime() / 1000);
          if (ts < minT) return null;
          const isOpen = e.action === 'OPEN';
          const isLong = e.side === 'LONG';
          return {
            time: ts,
            position: isLong ? 'belowBar' : 'aboveBar',
            color: isOpen ? (isLong ? '#10b981' : '#ef4444') : '#f59e0b',
            shape: isOpen ? (isLong ? 'arrowUp' : 'arrowDown') : 'circle',
            text: `${isOpen ? e.side : 'EXIT'} ${Number(e.qty).toFixed(2)} @ $${Number(e.price).toFixed(4)}`,
          };
        })
        .filter(Boolean)
        .sort((a, b) => a.time - b.time);
      tvMidSeries.setMarkers(markers);
    }
  }

  // Live Open Position horizontal lines (Entry, TP, SL, Trailing)
  clearPositionLines();
  const pos = getActivePosition(s);
  if (pos && pos.ticker === s.active_ticker) {
    const targets = computePosTargets(s, pos);
    tvEntryLine = tvMidSeries.createPriceLine({
      price: pos.entry_price,
      color: '#60a5fa',
      lineWidth: 2,
      lineStyle: LightweightCharts.LineStyle.Solid,
      axisLabelVisible: true,
      title: `ENTRY ${pos.side} x${pos.qty.toFixed(2)}`,
    });
    tvTPLine = tvMidSeries.createPriceLine({
      price: targets.tp,
      color: '#10b981',
      lineWidth: 1,
      lineStyle: LightweightCharts.LineStyle.Dashed,
      axisLabelVisible: true,
      title: `TP (+${targets.tpBps} bps)`,
    });
    tvSLLine = tvMidSeries.createPriceLine({
      price: targets.sl,
      color: '#ef4444',
      lineWidth: 1,
      lineStyle: LightweightCharts.LineStyle.Dashed,
      axisLabelVisible: true,
      title: `SL (-${targets.slBps} bps)`,
    });
    if (targets.trail > 0) {
      tvTrailLine = tvMidSeries.createPriceLine({
        price: targets.trail,
        color: '#f59e0b',
        lineWidth: 1,
        lineStyle: LightweightCharts.LineStyle.Dotted,
        axisLabelVisible: true,
        title: 'TRAIL STOP',
      });
    }
  }

  // 2. Equity Curve
  if (tvEquitySeries && s.stats && s.stats.equity_curve && s.stats.equity_curve.length > 0) {
    const eqPts = dedupeTimedPoints(s.stats.equity_curve.map((pt, idx) => ({
      time: Math.floor(new Date(pt.ts).getTime() / 1000) + idx,
      value: pt.equity_usd,
    })));
    if (eqPts.length) tvEquitySeries.setData(eqPts);
  }

  // 3. If TradingView Full tab is open and ticker changed, refresh widget symbol
  if (activeChartTab === 'tvfull') {
    ensureTVFullWidget(s.active_ticker, s.market);
  }
}

function mapKalshiPerpToTVSymbol(ticker, market) {
  const t = (ticker || '').toUpperCase();
  const map = {
    KXBTCPERP: 'COINBASE:BTCUSD',
    KXETHPERP: 'COINBASE:ETHUSD',
    KXSOLPERP: 'COINBASE:SOLUSD',
    KXDOGEPERP: 'COINBASE:DOGEUSD',
    KXXRPPERP: 'COINBASE:XRPUSD',
    KXADAPERP: 'COINBASE:ADAUSD',
    KXAAVEPERP: 'COINBASE:AAVEUSD',
    KXBCHPERP: 'COINBASE:BCHUSD',
    KXGOLDPERP: 'OANDA:XAUUSD',
    KXSILVERPERP: 'OANDA:XAGUSD',
    KXCOPPERPERP: 'OANDA:XCUUSD',
    KXUS500PERP: 'AMEX:SPY',
    KXUSTECH100PERP: 'NASDAQ:QQQ',
    KXUS2000PERP: 'AMEX:IWM',
    KXEURUSDPERP: 'FX:EURUSD',
    KXGBPUSDPERP: 'FX:GBPUSD',
    KXUSDJPYPERP: 'FX:USDJPY',
    KXAUDUSDPERP: 'FX:AUDUSD',
    KXEURCHFPERP: 'FX:EURCHF',
    KXBRENTFUTURE: 'TVC:UKOIL',
    KXHHGASFUTURE: 'NYMEX:NG1!',
  };
  if (map[t]) return map[t];
  if (market && market.asset_class === 'Equities' && market.underlying_ticker) {
    return market.underlying_ticker.toUpperCase();
  }
  const stripped = t.replace(/^KX/, '').replace(/PERP$/, '');
  return stripped || 'COINBASE:BTCUSD';
}

function ensureTVFullWidget(ticker, market) {
  const sym = mapKalshiPerpToTVSymbol(ticker, market);
  if (tvFullLoadedSymbol === sym) return;
  tvFullLoadedSymbol = sym;
  const container = $('tvFullContainer');
  container.innerHTML = `<div id="tv_advanced_embed" style="width:100%;height:100%;"></div>`;

  const renderWidget = () => {
    if (typeof TradingView === 'undefined') return;
    new TradingView.widget({
      autosize: true,
      symbol: sym,
      interval: '1',
      timezone: 'Etc/UTC',
      theme: 'dark',
      style: '1',
      locale: 'en',
      toolbar_bg: '#0d1320',
      enable_publishing: false,
      hide_top_toolbar: false,
      allow_symbol_change: true,
      container_id: 'tv_advanced_embed',
    });
  };

  if (typeof TradingView !== 'undefined') {
    renderWidget();
  } else {
    const sc = document.createElement('script');
    sc.src = 'https://s3.tradingview.com/tv.js';
    sc.onload = renderWidget;
    document.head.appendChild(sc);
  }
}

function resizeCharts() {
  if (tvLiveChart && $('tvLiveContainer')) {
    const r = $('tvLiveContainer').getBoundingClientRect();
    if (r.width > 10 && r.height > 10) tvLiveChart.applyOptions({ width: r.width, height: r.height });
  }
  if (tvEquityChart && $('tvEquityContainer')) {
    const r = $('tvEquityContainer').getBoundingClientRect();
    if (r.width > 10 && r.height > 10) tvEquityChart.applyOptions({ width: r.width, height: r.height });
  }
}

// --- Actions ---
async function searchMarkets(overrideQuery) {
  const q = overrideQuery !== undefined ? overrideQuery : $('marketSearchInput').value.trim();
  $('marketList').innerHTML = '<div class="empty-msg">Fetching live Kalshi Perps...</div>';
  try {
    const url = `/api/markets/search?q=${encodeURIComponent(q)}&asset_class=${encodeURIComponent(activeAssetClass)}`;
    const data = await api(url);
    renderMarketList(data.markets || []);
  } catch (e) {
    $('marketList').innerHTML = `<div class="empty-msg neg">${escapeHTML(e.message)}</div>`;
  }
}

async function loadAssetClass(cls) {
  activeAssetClass = cls;
  $('marketSearchInput').value = '';
  await searchMarkets('');
}

function renderMarketList(markets) {
  const box = $('marketList');
  if (!markets.length) {
    box.innerHTML = '<div class="empty-msg">No matching Perps found.</div>';
    return;
  }
  const active = currentState?.active_ticker;
  box.innerHTML = markets.map(m => {
    const bid = Number(m.bid || 0);
    const ask = Number(m.ask || 0);
    const mid = (bid + ask) / 2;
    const spBps = mid > 0 ? (((ask - bid) / mid) * 10000).toFixed(1) + ' bps' : '--';
    const vol = fmtVol(m.volume_24h_notional_value_dollars);
    const lev = m.leverage_estimate ? m.leverage_estimate.toFixed(1) + 'x' : '--';
    return `<div class="market-item ${m.ticker === active ? 'selected' : ''}" onclick="selectInstrument('${m.ticker}')">
      <div class="mi-top">
        <span class="mi-ticker mono">${m.ticker}</span>
        <span class="mono small pos">${fmtPx(bid)} / ${fmtPx(ask)}</span>
      </div>
      <div class="mi-title">${escapeHTML(m.title || m.underlying_ticker)} <span class="muted">(${m.asset_class} • ${lev})</span></div>
      <div class="mi-meta mono">
        <span>Sp: ${spBps}</span>
        <span>24h: ${vol}</span>
      </div>
    </div>`;
  }).join('');
}

async function selectInstrument(ticker) {
  try {
    tvFullLoadedSymbol = '';
    await api('/api/instrument/select', {
      method: 'POST',
      body: JSON.stringify({ ticker }),
    });
    if (currentConfig) currentConfig.active_ticker = ticker;
    showToast('Switched Perp to ' + ticker);
  } catch (e) {
    showToast(e.message, true);
  }
}

async function startBot() {
  if (currentConfig?.mode === 'LIVE') {
    if (!confirm('You are in LIVE REAL-MONEY PERPS MODE ($12 collateral). Start automated trading now?')) return;
  }
  try {
    await api('/api/bot/start', { method: 'POST' });
    showToast('Perps scalping bot started — scanning & consulting Ollama now!');
  } catch (e) { showToast(e.message, true); }
}

async function stopBot() {
  try {
    await api('/api/bot/stop', { method: 'POST' });
    showToast('Trading paused (live feed still running).');
  } catch (e) { showToast(e.message, true); }
}

async function triggerKillSwitch() {
  const flatten = confirm('EMERGENCY PERPS KILL SWITCH:\n\nOK = Stop bot + Cancel ALL /margin/orders + FLATTEN ALL open positions\nCancel = Stop bot + Cancel ALL /margin/orders only');
  try {
    await api('/api/bot/kill', { method: 'POST', body: JSON.stringify({ flatten }) });
    showToast('KILL SWITCH EXECUTED!', true);
  } catch (e) { showToast(e.message, true); }
}

async function manualTrade(action) {
  const qty = parseFloat($('manualQty').value || '0');
  try {
    await api('/api/trade/manual', { method: 'POST', body: JSON.stringify({ action, qty }) });
    showToast(`Executed manual ${action}`);
  } catch (e) { showToast(e.message, true); }
}

async function manualClose() {
  try {
    const pos = getActivePosition(currentState);
    const tkr = pos?.ticker || currentState?.active_ticker || '';
    await api('/api/trade/close', { method: 'POST', body: JSON.stringify({ ticker: tkr }) });
    showToast(`Closed open Perps position${tkr ? ' (' + tkr + ')' : ''}`);
  } catch (e) { showToast(e.message, true); }
}

async function analyzeNow() {
  try {
    await api('/api/ai/analyze', { method: 'POST' });
    showToast('Consulting local Ollama on live Perps book...');
  } catch (e) { showToast(e.message, true); }
}

async function testOllama(inModal = false) {
  try {
    const res = await api('/api/ollama/test', { method: 'POST' });
    const cnt = (res.models || []).length;
    const msg = `Connected! ${cnt} local model(s) found.`;
    if (inModal) $('ollamaTestResult').textContent = msg;
    showToast('Ollama: ' + msg);
  } catch (e) {
    if (inModal) $('ollamaTestResult').textContent = e.message;
    showToast('Ollama offline: ' + e.message, true);
  }
}

async function testKalshiAuth() {
  $('kalshiTestResult').textContent = 'Testing /margin/balance...';
  try {
    await saveSettings(false);
    const res = await api('/api/kalshi/test', { method: 'POST' });
    $('kalshiTestResult').textContent = `OK! Avail: $${res.available_balance} | Equity: $${res.account_equity} | Settled: $${res.settled_funds}`;
    showToast('Kalshi Perps API authenticated!');
  } catch (e) {
    $('kalshiTestResult').textContent = e.message;
    showToast('Kalshi Perps Auth Error: ' + e.message, true);
  }
}

async function quickUpdateAI() {
  if (!currentConfig) currentConfig = await api('/api/config');
  currentConfig.ollama_model = $('quickModelSelect').value || currentConfig.ollama_model;
  currentConfig.strategy_mode = $('quickStrategySelect').value;
  currentConfig.signal_threshold = parseFloat($('quickSensitivity').value) || 0.14;
  try {
    await api('/api/config', { method: 'POST', body: JSON.stringify(currentConfig) });
    showToast(`Applied: ${currentConfig.strategy_mode} | ${currentConfig.ollama_model} | thresh ${currentConfig.signal_threshold}`);
  } catch (e) { showToast(e.message, true); }
}

async function setHoldTime(sec) {
  if (!currentConfig) currentConfig = await api('/api/config');
  currentConfig.max_hold_seconds = sec;
  try {
    await api('/api/config', { method: 'POST', body: JSON.stringify(currentConfig) });
    highlightHoldChip(sec);
    showToast(`Max trade hold timer set to ${sec}s`);
  } catch (e) { showToast(e.message, true); }
}

function highlightHoldChip(sec) {
  [15, 30, 60, 180].forEach(v => {
    const el = $('hold' + v);
    if (el) el.classList.toggle('chip-accent', Number(sec) === v);
  });
}

async function applySpeedPreset(preset) {
  if (!currentConfig) currentConfig = await api('/api/config');
  if (preset === 'turbo') {
    currentConfig.poll_interval_ms = 250;
    currentConfig.ai_call_interval_sec = 4;
    currentConfig.cooldown_seconds = 2;
    currentConfig.signal_threshold = 0.10;
    currentConfig.prefer_maker_orders = false;
    currentConfig.take_profit_bps = 18;
    currentConfig.stop_loss_bps = 14;
    currentConfig.trailing_stop_bps = 8;
    currentConfig.max_hold_seconds = 30;
    currentConfig.min_net_edge_bps = 0;
  } else if (preset === 'fast') {
    currentConfig.poll_interval_ms = 400;
    currentConfig.ai_call_interval_sec = 5;
    currentConfig.cooldown_seconds = 3;
    currentConfig.signal_threshold = 0.14;
    currentConfig.prefer_maker_orders = false;
    currentConfig.take_profit_bps = 25;
    currentConfig.stop_loss_bps = 18;
    currentConfig.trailing_stop_bps = 10;
    currentConfig.max_hold_seconds = 60;
    currentConfig.min_net_edge_bps = 0;
  } else {
    currentConfig.poll_interval_ms = 800;
    currentConfig.ai_call_interval_sec = 8;
    currentConfig.cooldown_seconds = 6;
    currentConfig.signal_threshold = 0.22;
    currentConfig.prefer_maker_orders = true;
    currentConfig.take_profit_bps = 35;
    currentConfig.stop_loss_bps = 22;
    currentConfig.trailing_stop_bps = 15;
    currentConfig.max_hold_seconds = 180;
    currentConfig.min_net_edge_bps = 6;
  }
  try {
    await api('/api/config', { method: 'POST', body: JSON.stringify(currentConfig) });
    highlightHoldChip(currentConfig.max_hold_seconds);
    showToast(`Speed preset "${preset.toUpperCase()}" applied (${currentConfig.poll_interval_ms}ms loop, ${currentConfig.max_hold_seconds}s hold)!`);
  } catch (e) { showToast(e.message, true); }
}

async function resetPaper() {
  const amt = prompt('Reset Paper Margin Collateral to ($ USD):', currentConfig?.starting_bankroll_usd || '12.00');
  if (!amt) return;
  try {
    await api('/api/ledger/reset-paper', { method: 'POST', body: JSON.stringify({ bankroll: parseFloat(amt) }) });
    showToast('Paper ledger reset to $' + parseFloat(amt).toFixed(2));
  } catch (e) { showToast(e.message, true); }
}

function exportCSV() {
  const mode = currentState?.mode || '';
  window.location.href = '/api/ledger/export.csv?mode=' + encodeURIComponent(mode);
}

// --- Built-In GitHub Auto-Updater ---
async function checkUpdates(notifyIfCurrent = false) {
  try {
    const info = await api('/api/update/check');
    latestReleaseInfo = info;
    if (info.current_version) {
      $('versionTag').textContent = 'v' + info.current_version;
    }
    const topBtn = $('btnUpdate');
    const modalBtn = $('btnApplyUpdateModal');
    const statusEl = $('updateStatusText');

    if (info.update_available) {
      topBtn.textContent = `⬆ Update v${info.latest_version}`;
      topBtn.classList.remove('hidden');
      if (modalBtn) modalBtn.classList.remove('hidden');
      if (statusEl) statusEl.textContent = `Update available: v${info.current_version} → v${info.latest_version}`;
      showToast(`New version v${info.latest_version} available on GitHub! Click ⬆ Update to install.`);
    } else {
      topBtn.classList.add('hidden');
      if (modalBtn) modalBtn.classList.add('hidden');
      if (statusEl) statusEl.textContent = `Up to date (v${info.current_version})`;
      if (notifyIfCurrent) showToast(`You are on the latest version (v${info.current_version}).`);
    }
  } catch (e) {
    if (notifyIfCurrent) showToast('Update check failed: ' + e.message, true);
  }
}

async function applyUpdate() {
  const ver = latestReleaseInfo?.latest_version || 'latest';
  if (!confirm(`Download and install KalshiAIScalper v${ver} from GitHub?\n\nThe bot will pause, swap the executable, and restart automatically.`)) return;
  showToast(`Downloading v${ver} from GitHub...`);
  try {
    const res = await api('/api/update/apply', { method: 'POST' });
    showToast(res.message || 'Updated! Restarting...');
    setTimeout(() => location.reload(), 3000);
  } catch (e) {
    showToast('Update failed: ' + e.message, true);
  }
}

// --- Settings modal ---
async function openSettings() {
  try {
    currentConfig = await api('/api/config');
    $('cfgMode').value = currentConfig.mode;
    $('cfgKeyID').value = currentConfig.kalshi_api_key_id || '';
    $('cfgKeyPath').value = currentConfig.kalshi_private_key_path || '';
    $('cfgKeyPEM').value = currentConfig.kalshi_private_key_pem || '';
    $('cfgOllamaURL').value = currentConfig.ollama_url || 'http://127.0.0.1:11434';
    $('cfgOllamaModel').value = currentConfig.ollama_model || '';
    $('cfgAIInterval').value = currentConfig.ai_call_interval_sec;
    $('cfgAIConf').value = currentConfig.min_ai_confidence;
    $('cfgTemp').value = currentConfig.ollama_temperature;
    $('cfgOllamaTimeout').value = currentConfig.ollama_timeout_sec;
    $('cfgBankroll').value = currentConfig.starting_bankroll_usd;
    $('cfgMaxMarginTrade').value = currentConfig.max_margin_per_trade_usd;
    $('cfgMaxTotalMargin').value = currentConfig.max_total_margin_usd;
    $('cfgMaxLeverage').value = currentConfig.max_leverage;
    $('cfgMaxDailyLoss').value = currentConfig.max_daily_loss_usd;
    $('cfgMaxConsecLoss').value = currentConfig.max_consecutive_losses;
    $('cfgTPBps').value = currentConfig.take_profit_bps;
    $('cfgSLBps').value = currentConfig.stop_loss_bps;
    $('cfgTrailBps').value = currentConfig.trailing_stop_bps;
    $('cfgMaxHold').value = currentConfig.max_hold_seconds;
    $('cfgSignalThresh').value = currentConfig.signal_threshold || 0.16;
    $('cfgMaxSpreadBps').value = currentConfig.max_spread_bps;
    $('cfgMinEdgeBps').value = currentConfig.min_net_edge_bps;
    $('cfgCooldown').value = currentConfig.cooldown_seconds;
    $('cfgPreferMaker').checked = !!currentConfig.prefer_maker_orders;
    updateModeWarning();
    $('settingsModal').classList.remove('hidden');
  } catch (e) { showToast(e.message, true); }
}

function closeSettings() { $('settingsModal').classList.add('hidden'); }
function updateModeWarning() { $('liveWarning').classList.toggle('hidden', $('cfgMode').value !== 'LIVE'); }

async function saveSettings(closeAfter = true) {
  const numOr = (val, def) => { const n = parseFloat(val); return Number.isFinite(n) ? n : def; };
  const intOr = (val, def) => { const n = parseInt(val, 10); return Number.isFinite(n) ? n : def; };
  const updated = {
    ...(currentConfig || {}),
    active_ticker: currentState?.active_ticker || currentConfig?.active_ticker || 'KXBTCPERP',
    mode: $('cfgMode').value,
    kalshi_api_key_id: $('cfgKeyID').value.trim(),
    kalshi_private_key_path: $('cfgKeyPath').value.trim(),
    kalshi_private_key_pem: $('cfgKeyPEM').value.trim(),
    ollama_url: $('cfgOllamaURL').value.trim(),
    ollama_model: $('cfgOllamaModel').value.trim(),
    ai_call_interval_sec: intOr($('cfgAIInterval').value, 5),
    min_ai_confidence: numOr($('cfgAIConf').value, 0.52),
    ollama_temperature: numOr($('cfgTemp').value, 0.1),
    ollama_timeout_sec: intOr($('cfgOllamaTimeout').value, 45),
    starting_bankroll_usd: numOr($('cfgBankroll').value, 12),
    max_margin_per_trade_usd: numOr($('cfgMaxMarginTrade').value, 4),
    max_total_margin_usd: numOr($('cfgMaxTotalMargin').value, 8),
    max_leverage: numOr($('cfgMaxLeverage').value, 3),
    max_daily_loss_usd: numOr($('cfgMaxDailyLoss').value, 3),
    max_consecutive_losses: intOr($('cfgMaxConsecLoss').value, 3),
    take_profit_bps: numOr($('cfgTPBps').value, 25),
    stop_loss_bps: numOr($('cfgSLBps').value, 18),
    trailing_stop_bps: numOr($('cfgTrailBps').value, 10),
    max_hold_seconds: intOr($('cfgMaxHold').value, 60),
    signal_threshold: numOr($('cfgSignalThresh').value, 0.14),
    max_spread_bps: numOr($('cfgMaxSpreadBps').value, 15),
    min_net_edge_bps: numOr($('cfgMinEdgeBps').value, 0),
    cooldown_seconds: intOr($('cfgCooldown').value, 3),
    prefer_maker_orders: $('cfgPreferMaker').checked,
  };
  await api('/api/config', { method: 'POST', body: JSON.stringify(updated) });
  currentConfig = updated;
  if (closeAfter) {
    closeSettings();
    showToast('Settings saved & applied!');
  }
}

function switchChart(tab) {
  activeChartTab = tab;
  $('tabPriceChart').classList.toggle('active', tab === 'price');
  $('tabTVFull').classList.toggle('active', tab === 'tvfull');
  $('tabEquityChart').classList.toggle('active', tab === 'equity');
  $('tvLiveContainer').classList.toggle('hidden', tab !== 'price');
  $('tvFullContainer').classList.toggle('hidden', tab !== 'tvfull');
  $('tvEquityContainer').classList.toggle('hidden', tab !== 'equity');
  if (tab === 'tvfull' && currentState) {
    ensureTVFullWidget(currentState.active_ticker, currentState.market);
  }
  setTimeout(resizeCharts, 40);
}

function switchLedgerTab(tab, btn) {
  document.querySelectorAll('.ledger-tabs .tab-btn').forEach(b => b.classList.remove('active'));
  btn.classList.add('active');
  document.querySelectorAll('.tab-pane').forEach(p => p.classList.remove('active'));
  $('tab-' + tab).classList.add('active');
}

function escapeHTML(str) {
  return String(str).replace(/[&<>"']/g, m => ({ '&':'&amp;', '<':'&lt;', '>':'&gt;', '"':'&quot;', "'":'&#39;' }[m]));
}

window.addEventListener('resize', resizeCharts);

(async function init() {
  initTVCharts();
  resizeCharts();
  try {
    currentConfig = await api('/api/config');
  } catch (_) {}
  connectStream();
  loadAssetClass('');
  testOllama(false).catch(() => {});
  checkUpdates(false).catch(() => {});
})();
