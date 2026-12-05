// @ts-nocheck
import * as d3 from 'd3';
import * as PIXI from 'pixi.js';
import { escapeHtml as _sharedEscapeHtml, safeHttpUrl } from './utils';
import { findLearningPath } from './pathfinder';
import type { AtlasData, NodeItem, EdgeItem } from './types';

void safeHttpUrl;
void findLearningPath;
void (null as unknown as AtlasData | NodeItem | EdgeItem);

// ══════════════════════════════════════════════════════════
// DATA
// ══════════════════════════════════════════════════════════
let DATA = null;
let LATEST_PROMPT_IQ = null;        // last /api/prompt-iq response — backs the dashboard tile modal

const DOMAIN_COLORS = {
  Language:'#3498db',Database:'#e74c3c',Auth:'#9b59b6',API:'#2ecc71',
  Frontend:'#f39c12',DevOps:'#1abc9c',Architecture:'#e67e22',Performance:'#e91e63',
  Security:'#ff5722',Testing:'#00bcd4',Tooling:'#8bc34a',Data:'#ff9800',Other:'#607d8b'
};
const CLASS_COLORS = {known:'#1d9e75',stale:'#e6a817',gap:'#e74c3c'};

async function loadData() {
  setProgress(20);
  try {
    const r = await fetch('/api/data');
    if (r.status === 401) { window.location.reload(); return; }
    if (!r.ok) throw new Error(`HTTP ${r.status}`);
    DATA = await r.json();
    setProgress(80);
    renderDashboard();
    updateStats();
    setProgress(100);
    setTimeout(() => setProgress(0), 400);
  } catch(e) {
    console.error('Failed to load data:', e);
    setProgress(0);
  }
}

async function refreshData() {
  try {
    const r = await fetch('/api/data');
    if (r.status === 401) { window.location.reload(); return; }
    if (!r.ok) throw new Error(`HTTP ${r.status}`);
    DATA = await r.json();
    if (currentTab === 'dashboard') renderDashboard();
    else if (currentTab === 'queue') renderQueue();
    else if (currentTab === 'map') mapOnDataRefresh();
    updateStats();
  } catch(e) {
    console.error('Failed to refresh data:', e);
  }
}

function setProgress(pct) {
  document.getElementById('loading-bar').style.width = pct + '%';
}

function updateStats() {
  if (!DATA) return;
  const topics = DATA.nodes.filter(n=>n.kind!=='domain'&&n.kind!=='user').length;
  const projs = Object.keys(DATA.projects||{}).length;
  const edges = DATA.edges.length;
  document.getElementById('stat-topics').innerHTML = `<b>${topics}</b> topics`;
  document.getElementById('stat-projects').innerHTML = `<b>${projs}</b> projects`;
  document.getElementById('stat-edges').innerHTML = `<b>${edges}</b> edges`;
}

// ══════════════════════════════════════════════════════════
// TAB SWITCHING
// ══════════════════════════════════════════════════════════
let currentTab = 'dashboard';
function switchTab(name) {
  if (currentTab === name) return;
  currentTab = name;
  document.querySelectorAll('.nav-btn').forEach(b => b.classList.toggle('active', b.dataset.tab === name));
  document.querySelectorAll('.tab-content').forEach(c => c.classList.remove('active'));
  const target = document.getElementById('tab-' + name);
  if (target) target.classList.add('active');

  if (name === 'map') {
    // Wait two frames so the canvas-host has its measured size.
    requestAnimationFrame(() => requestAnimationFrame(() => {
      initSpaceMap();
    }));
  } else if (name === 'queue') {
    renderQueue();
  } else if (name === 'dashboard') {
    renderDashboard();
  } else if (name === 'feedback') {
    loadFeedback();
  } else if (name === 'recycle') {
    loadRecycleBin();
  }
}

// ══════════════════════════════════════════════════════════
// PROJECTS TAB
// ══════════════════════════════════════════════════════════
function renderProjects() {
  if (!DATA) return;
  const grid = document.getElementById('cards-grid');
  grid.innerHTML = '';
  const sorted = Object.entries(DATA.projects).sort((a,b)=>b[1].topicCount-a[1].topicCount);
  for (const [repo, info] of sorted) {
    const {topicCount, domains, health} = info;
    const total = health.known+health.fading+health.gap||1;
    const healthPct = Math.round(health.known/total*100);
    const summary = DATA.summaries?.[repo] || '';
    const card = document.createElement('div');
    card.className = 'project-card';
    card.onclick = e => { if (!e.target.classList.contains('card-quiz-btn')) drillIntoProject(repo); };
    // domain bar segments
    const domainEntries = Object.entries(domains).sort((a,b)=>b[1]-a[1]);
    const totalD = domainEntries.reduce((s,[,v])=>s+v,0)||1;
    const domainBarHTML = domainEntries.map(([d,v])=>
      `<div class="seg" style="width:${v/totalD*100}%;background:${DOMAIN_COLORS[d]||'#607d8b'}" title="${escapeHtml(d)}: ${v}"></div>`
    ).join('');
    card.innerHTML = `
      <div class="card-header">
        <span class="card-name" title="${escapeHtml(repo)}">${escapeHtml(repo)}</span>
        <button class="card-quiz-btn">Quiz ▶</button>
      </div>
      ${summary ? `<div class="card-summary" title="${escapeHtml(summary)}">${escapeHtml(summary)}</div>` : ''}
      <div class="card-stats">
        <span class="stat"><b>${topicCount}</b> topics</span>
        <span class="stat"><b style="color:#1d9e75">${health.known}</b> known</span>
        <span class="stat"><b style="color:#e74c3c">${health.gap}</b> gap</span>
      </div>
      <div class="card-bar">${domainBarHTML}</div>
      <div class="card-health-row">
        <span>Health</span>
        <div class="card-health-bar"><div class="card-health-fill" style="width:${healthPct}%"></div></div>
        <span>${healthPct}%</span>
      </div>`;
    const quizBtn = card.querySelector('.card-quiz-btn');
    if (quizBtn) quizBtn.addEventListener('click', (e) => { e.stopPropagation(); quizProject(repo); });
    grid.appendChild(card);
  }
  if (typeof d3 !== 'undefined') {
    renderChord();
    renderDomainMix();
    renderTimeline();
  }
}

function drillIntoProject(repo) {
  // Switch to the map tab and warp to the most-recently-touched topic in the
  // requested repo. ALSO apply the project filter so non-repo nodes dim out —
  // gives the user a focused view on the project they clicked.
  if (!DATA) return;
  pendingProjectFilter = repo;
  const items = (DATA.nodes || [])
    .filter(n => n.kind !== 'domain' && n.kind !== 'user' && n.repo === repo);
  if (items.length === 0) { switchTab('map'); return; }
  items.sort((a, b) => (b.created_at || '').localeCompare(a.created_at || ''));
  pendingWarpTarget = items[0].id;
  pendingSelectAfterWarp = true;
  switchTab('map');
}

// ── chord diagram
function renderChord() {
  if (!DATA || !DATA.nodes || !DATA.edges) return;
  const svg = document.getElementById('chord-svg');
  if (!svg) return;
  const W = Math.max(320, svg.parentElement.clientWidth - 24);
  const H = 380;
  svg.setAttribute('viewBox', `0 0 ${W} ${H}`);
  svg.innerHTML = '';

  // Build cross-project topic sets per repo pair. A cross-project topic is
  // a topic that has at least one edge to a topic in a different repo. The
  // ribbon thickness = number of shared topics in that pair.
  const nodeById = Object.fromEntries(DATA.nodes.map(n => [n.id, n]));
  const topicsByPair = new Map();
  for (const e of DATA.edges) {
    const sId = typeof e.source === 'object' ? e.source.id : e.source;
    const tId = typeof e.target === 'object' ? e.target.id : e.target;
    const s = nodeById[sId], t = nodeById[tId];
    if (!s || !t) continue;
    if (s.kind === 'user' || s.kind === 'domain') continue;
    if (t.kind === 'user' || t.kind === 'domain') continue;
    const sr = s.repo || '', tr = t.repo || '';
    if (!sr || !tr || sr === tr) continue;
    const key = [sr, tr].sort().join('|');
    if (!topicsByPair.has(key)) topicsByPair.set(key, new Set());
    topicsByPair.get(key).add(sId);
    topicsByPair.get(key).add(tId);
  }
  if (topicsByPair.size === 0) {
    const t = document.createElementNS('http://www.w3.org/2000/svg', 'text');
    t.setAttribute('x', '50%'); t.setAttribute('y', '50%');
    t.setAttribute('text-anchor', 'middle'); t.setAttribute('fill', '#555e7a');
    t.setAttribute('font-size', '11');
    t.textContent = 'no cross-project topics yet — add edges that span repos';
    svg.appendChild(t);
    return;
  }

  const repos = [...new Set([...topicsByPair.keys()].flatMap(k => k.split('|')))].sort();
  if (repos.length < 2) return;
  const n = repos.length;
  const index = Object.fromEntries(repos.map((r, i) => [r, i]));
  const mat = Array.from({length:n}, () => Array(n).fill(0));
  for (const [key, set] of topicsByPair) {
    const [a, b] = key.split('|');
    const i = index[a], j = index[b];
    if (i === undefined || j === undefined) continue;
    mat[i][j] = set.size;
    mat[j][i] = set.size;
  }

  const d3svg = d3.select(svg);
  const cx = W/2, cy = H/2, outerR = Math.min(cx,cy) - 60, innerR = outerR - 16;
  const chord = d3.chord().padAngle(.04).sortSubgroups(d3.descending)(mat);
  const colors = repos.map((_, i) => d3.schemeTableau10[i % 10]);
  const arc = d3.arc().innerRadius(innerR).outerRadius(outerR);
  const ribbon = d3.ribbon().radius(innerR);

  const g = d3svg.append('g').attr('transform', `translate(${cx},${cy})`);

  // Repo arcs
  g.selectAll('path.arc').data(chord.groups).enter().append('path').attr('class','arc')
    .attr('d', arc).attr('fill', d => colors[d.index]).attr('stroke', '#0f1117').attr('opacity', .85)
    .on('mouseover', (ev, d) => showTip(ev, repos[d.index] + '\n' + d3.sum(mat[d.index]) + ' shared topics'))
    .on('mousemove', moveTip).on('mouseleave', hideTip);

  // Leader lines from arc rim outward
  g.selectAll('line.leader').data(chord.groups).enter().append('line').attr('class', 'leader')
    .each(d => { d.angle = (d.startAngle + d.endAngle) / 2; })
    .attr('x1', d => Math.cos(d.angle - Math.PI/2) * (outerR + 2))
    .attr('y1', d => Math.sin(d.angle - Math.PI/2) * (outerR + 2))
    .attr('x2', d => Math.cos(d.angle - Math.PI/2) * (outerR + 14))
    .attr('y2', d => Math.sin(d.angle - Math.PI/2) * (outerR + 14))
    .attr('stroke', '#3d4468').attr('stroke-width', 1);

  // Full repo labels at the leader endpoint (no truncation)
  g.selectAll('text.label').data(chord.groups).enter().append('text').attr('class', 'label')
    .attr('dy', '0.35em')
    .attr('transform', d => `rotate(${d.angle*180/Math.PI - 90}) translate(${outerR + 18}) ${d.angle > Math.PI ? 'rotate(180)' : ''}`)
    .attr('text-anchor', d => d.angle > Math.PI ? 'end' : 'start')
    .attr('fill', '#a4adc4').attr('font-size', '10px').attr('font-weight', '500')
    .text(d => repos[d.index]);

  // Ribbons — click opens the topic list for that repo pair
  g.selectAll('path.ribbon').data(chord).enter().append('path').attr('class','ribbon')
    .attr('d', ribbon).attr('fill', d => colors[d.source.index]).attr('opacity', .35).attr('stroke', 'none')
    .style('cursor', 'pointer')
    .on('mouseover', (ev, d) => {
      const a = repos[d.source.index], b = repos[d.target.index];
      const key = [a, b].sort().join('|');
      const set = topicsByPair.get(key);
      showTip(ev, `${a} ↔ ${b}: ${set ? set.size : 0} shared topics — click to inspect`);
    })
    .on('mousemove', moveTip).on('mouseleave', hideTip)
    .on('click', (ev, d) => {
      hideTip();
      openCrossProjectTopics(repos[d.source.index], repos[d.target.index]);
    });
}

// Open a picker modal listing every cross-project topic between the two
// repos. Selecting a topic switches to the Explorer and warps to it.
function openCrossProjectTopics(a, b) {
  if (!DATA) return;
  const nodeById = Object.fromEntries(DATA.nodes.map(n => [n.id, n]));
  const ids = new Set();
  for (const e of DATA.edges) {
    const sId = typeof e.source === 'object' ? e.source.id : e.source;
    const tId = typeof e.target === 'object' ? e.target.id : e.target;
    const s = nodeById[sId], t = nodeById[tId];
    if (!s || !t) continue;
    if (s.kind === 'user' || s.kind === 'domain') continue;
    if (t.kind === 'user' || t.kind === 'domain') continue;
    const sr = s.repo || '', tr = t.repo || '';
    const match = (sr === a && tr === b) || (sr === b && tr === a);
    if (!match) continue;
    ids.add(sId); ids.add(tId);
  }
  const topics = [...ids].map(id => nodeById[id]).filter(Boolean)
    .sort((p, q) => p.topic.localeCompare(q.topic));
  showPickerModal(
    `${a} ↔ ${b}`,
    `${topics.length} shared topic${topics.length === 1 ? '' : 's'} — pick one to open in the Explorer`,
    topics.map(t => ({
      label: t.topic,
      sub: `${t.domain || 'Other'} · ${t.repo || '—'} · ${Math.round((t.recall_now || 0) * 100)}%`,
      onPick: () => {
        pendingWarpTarget = t.id;
        pendingSelectAfterWarp = true;     // open the detail panel after the warp lands
        switchTab('map');
      },
    })),
  );
}

// ── timeline (rows = projects OR domains, controlled by timelineMode)
let timelineMode = 'repo';   // 'repo' | 'domain'
function setTimelineMode(mode) {
  timelineMode = mode;
  document.querySelectorAll('.timeline-mode-btn').forEach(b => b.classList.toggle('active', b.dataset.mode === mode));
  renderTimeline();
}

function renderTimeline() {
  if (!DATA || !DATA.timeline || DATA.timeline.length === 0) return;
  const svg = document.getElementById('timeline-svg');
  const W = Math.max(400, svg.parentElement.clientWidth - 24);
  const groupKey = timelineMode === 'domain' ? 'domain' : 'repo';

  const parseDate = d3.timeParse('%Y-%m-%d');
  const points = DATA.timeline.map(d => ({ ...d, date: parseDate(d.date) || new Date(d.date) }))
    .filter(d => d.date && !isNaN(d.date));
  if (points.length === 0) return;

  const groups = [...new Set(points.map(d => d[groupKey] || 'Other'))].sort();
  const rowH = 24;
  const H = Math.max(220, 30 + groups.length * rowH);
  svg.setAttribute('viewBox', `0 0 ${W} ${H}`);
  svg.innerHTML = '';

  const colors = groupKey === 'domain'
    ? Object.fromEntries(groups.map(g => [g, DOMAIN_COLORS[g] || '#607d8b']))
    : Object.fromEntries(groups.map((g, i) => [g, d3.schemeTableau10[i % 10]]));

  const margin = { top: 10, right: 10, bottom: 30, left: 110 };
  const iW = W - margin.left - margin.right, iH = H - margin.top - margin.bottom;

  const x = d3.scaleTime().domain(d3.extent(points, d => d.date)).range([0, iW]);
  const y = d3.scaleBand().domain(groups).range([0, iH]).padding(.35);

  const d3svg = d3.select(svg);
  const g = d3svg.append('g').attr('transform', `translate(${margin.left},${margin.top})`);

  // X axis
  g.append('g').attr('transform', `translate(0,${iH})`)
    .call(d3.axisBottom(x).ticks(6).tickSize(-iH))
    .call(gg => {
      gg.select('.domain').attr('stroke', '#2d3148');
      gg.selectAll('.tick line').attr('stroke', '#1e2340');
      gg.selectAll('text').attr('fill', '#555e7a').attr('font-size', '10px');
    });

  // Y axis (group labels)
  g.append('g').call(d3.axisLeft(y).tickSize(0))
    .call(gg => {
      gg.select('.domain').remove();
      gg.selectAll('text').attr('fill', '#8892a4').attr('font-size', '11px')
        .attr('x', -8).attr('text-anchor', 'end');
    });

  // Row backgrounds for readability
  g.selectAll('rect.row').data(groups).enter().append('rect').attr('class', 'row')
    .attr('x', 0).attr('y', d => y(d))
    .attr('width', iW).attr('height', y.bandwidth())
    .attr('fill', '#0f1629').attr('rx', 4);

  // Coloured stripe per group
  g.selectAll('rect.stripe').data(groups).enter().append('rect').attr('class', 'stripe')
    .attr('x', -4).attr('y', d => y(d))
    .attr('width', 3).attr('height', y.bandwidth())
    .attr('fill', d => colors[d]).attr('rx', 1.5);

  // Topic dots — clickable; warp into Explorer at the topic with its detail
  // panel auto-opened. Looks up the node by topic name (timeline payload
  // doesn't include node id today).
  g.selectAll('circle.topic').data(points).enter().append('circle').attr('class', 'topic')
    .attr('cx', d => x(d.date))
    .attr('cy', d => y(d[groupKey] || 'Other') + y.bandwidth() / 2)
    .attr('r', 4)
    .attr('fill', d => colors[d[groupKey] || 'Other'] || '#607d8b')
    .attr('opacity', .8)
    .style('cursor', 'pointer')
    .on('mouseover', (ev, d) => showTip(ev, `${d.topic}\n${d.repo} · ${d.domain}\n${d.date.toDateString()}\nclick to open in Explorer`))
    .on('mousemove', moveTip).on('mouseleave', hideTip)
    .on('click', (ev, d) => {
      hideTip();
      const node = (DATA.nodes || []).find(n => n.topic === d.topic && n.kind !== 'domain' && n.kind !== 'user');
      if (!node) { switchTab('map'); return; }
      pendingWarpTarget = node.id;
      pendingSelectAfterWarp = true;
      switchTab('map');
    });
}

// ── domain mix donut (NEW for Projects tab — replaces the second chord box)
function renderDomainMix() {
  if (!DATA) return;
  const svg = document.getElementById('domain-mix-svg');
  if (!svg) return;
  const W = Math.max(200, svg.parentElement.clientWidth - 24);
  const H = 320;
  svg.setAttribute('viewBox', `0 0 ${W} ${H}`);
  svg.innerHTML = '';

  const tally = {};
  for (const n of DATA.nodes) {
    if (n.kind === 'domain' || n.kind === 'user') continue;
    const d = n.domain || 'Other';
    tally[d] = (tally[d] || 0) + 1;
  }
  const data = Object.entries(tally).map(([d, c]) => ({ domain: d, count: c }))
    .sort((a, b) => b.count - a.count);
  if (data.length === 0) return;

  const total = data.reduce((s, x) => s + x.count, 0);
  const cx = W / 2, cy = H / 2;
  const r = Math.min(cx, cy) - 30;
  const ir = r - 28;

  const arc = d3.arc().innerRadius(ir).outerRadius(r);
  const pie = d3.pie().value(d => d.count).sort(null);

  const d3svg = d3.select(svg);
  const g = d3svg.append('g').attr('transform', `translate(${cx},${cy})`);

  g.selectAll('path').data(pie(data)).enter().append('path')
    .attr('d', arc)
    .attr('fill', d => DOMAIN_COLORS[d.data.domain] || '#607d8b')
    .attr('stroke', '#0f1117').attr('stroke-width', 1.5)
    .attr('opacity', .85)
    .style('cursor', 'pointer')
    .on('mouseover', (ev, d) => showTip(ev, `${d.data.domain}: ${d.data.count} topic${d.data.count === 1 ? '' : 's'} (${Math.round(d.data.count/total*100)}%) — click to open in Explorer`))
    .on('mousemove', moveTip).on('mouseleave', hideTip)
    .on('click', (ev, d) => { hideTip(); warpToDomainByName(d.data.domain); });

  // Centre label: total topics
  g.append('text').attr('text-anchor', 'middle').attr('dy', '-0.2em')
    .attr('fill', '#c4cde0').attr('font-size', '24px').attr('font-weight', '700')
    .text(total);
  g.append('text').attr('text-anchor', 'middle').attr('dy', '1.2em')
    .attr('fill', '#555e7a').attr('font-size', '10px')
    .attr('text-transform', 'uppercase').text('topics');

  // Compact legend below
  const legend = d3svg.append('g').attr('transform', `translate(10, ${H - 14})`);
  let xPos = 0;
  data.slice(0, 6).forEach(d => {
    const txt = `${d.domain} ${d.count}`;
    legend.append('rect').attr('x', xPos).attr('y', -8).attr('width', 8).attr('height', 8)
      .attr('fill', DOMAIN_COLORS[d.domain] || '#607d8b').attr('rx', 2);
    const label = legend.append('text').attr('x', xPos + 12).attr('y', 0)
      .attr('fill', '#8892a4').attr('font-size', '10px').text(txt);
    xPos += 12 + label.node().getBBox().width + 14;
  });
}

// tooltip helpers
function showTip(ev, text) {
  const tip = document.getElementById('tooltip');
  tip.style.whiteSpace = 'pre-line';
  tip.textContent = String(text == null ? '' : text);
  tip.style.display = 'block';
  moveTip(ev);
}
function moveTip(ev) {
  const tip = document.getElementById('tooltip');
  tip.style.left = (ev.clientX+12)+'px';
  tip.style.top = (ev.clientY-10)+'px';
}
function hideTip() { document.getElementById('tooltip').style.display='none'; }

// ══════════════════════════════════════════════════════════
// MAP TAB — Space (PIXI canvas, deterministic layout, viewport-culled)
// ══════════════════════════════════════════════════════════
//
// Domain stars + topic planets on a fixed spatial layout shipped from the
// server. Camera-only navigation: drag to pan, wheel to zoom, click a star
// in the bottom HUD to warp. Filters dim non-matches and pulse matches —
// nothing is hidden, so spatial memory stays intact.
//
// Bounded RAM: only nodes inside the viewport (+ 1-hop & 2-hop neighbours)
// have PIXI graphics. Beyond that, graphics are destroyed; pan back and
// they're recreated. Nothing is ever simulated — positions are static, only
// a tiny vertical bob keeps the map alive.

let mapApp = null, mapWorld = null;
let mapEdgeGfx = null, mapNodeLayer = null, mapLabelLayer = null, mapHaloGfx = null;
let mapStarfieldGfx = null;
let mapCameraX = 0, mapCameraY = 0, mapCameraK = 0.5;
let mapHost = null;
let mapNodesById = new Map();
let mapAdj = new Map();
let mapLiveNodes = new Map();   // id → { gfx, label, labelOff, radius }
let mapLiveTier = new Map();    // id → 0 inView · 1 oneHop · 2 twoHop
let mapHoverId = null;
let mapWarping = false;
let mapWarpHistory = [];
let mapInitialised = false;
let mapStarBtns = new Map();
let mapSearchQuery = '';
let mapSearchMatches = new Set();
let mapChartMode = false;             // chart-your-learning-path multi-select
let mapProjectFilter = '';            // '' = all projects; otherwise a repo name to spotlight
let mapStatusFilter = '';             // '' = all; 'due' | 'gap' | 'grace' | 'known'
let mapHintTimer = null;
let mapResizeQueued = false;

// External entry-points referenced by switchTab() etc.
let pendingWarpTarget = null;
let pendingSelectAfterWarp = false;  // when true, also open the node's detail panel after warp
let pendingProjectFilter = null;     // repo name to apply to the map's project filter on activation
let pendingProjectMode = null;       // legacy compat — drillIntoProject uses warp instead
let selectedNode = null;             // id of node shown in detail panel
let selectedSet = new Set();         // multi-select for "Quiz selected"

const MAP_BOB_AMP_BASE = 2.0;
const MAP_BOB_AMP_MATCH = 6.0;
const MAP_K_MIN = 0.08, MAP_K_MAX = 2.4;
const MAP_INITIAL_K = 0.45;
const MAP_VIEWPORT_PAD = 220;
const MAP_WARP_MS = 750;

// Render-budget caps. Live PIXI sprites never exceed (CAP_INVIEW + CAP_1HOP +
// CAP_2HOP + #stars + 1). Tier sets are filled by proximity to the viewport
// centre and then expanded one hop at a time.
const MAP_CAP_INVIEW = 400;
const MAP_CAP_1HOP   = 150;
const MAP_CAP_2HOP   = 100;

// LOD thresholds. Hysteresis on the starfield boundary so wiggling at the
// edge doesn't thrash the sprite pool.
const MAP_LOD_EDGES_K      = 0.40;
const MAP_LOD_STARFIELD_IN = 0.22;   // below this → starfield
const MAP_LOD_STARFIELD_OUT= 0.28;   // above this → individual sprites
// Cursor-revealed edges + labels. Screen-pixel sizes — converted to world
// units at draw time, so dashes and label callouts look identical at every
// zoom level.
const MAP_EDGE_REVEAL_PX   = 240;    // edges fade in within this radius of cursor
const MAP_LABEL_REVEAL_PX  = 130;    // topic labels reveal in a tighter spotlight
const MAP_LABEL_OFFSET_PX  = 38;     // distance from node centre to label endpoint
const MAP_DASH_LEN_PX      = 6;
const MAP_DASH_GAP_PX      = 5;
const MAP_DASH_SPEED_PX    = 26;     // dashes flow src → tgt at this px/sec
let mapStarfieldMode = false;
let mapCursorWorld = null;           // {x, y} in world units, or null when off-canvas

// Per-domain accent colour for HUD pills + star fills. Falls back to a soft
// blue for unknown domains.
const DOMAIN_HUE = {
  'Language': '#7c9ef3', 'Database': '#1d9e75', 'Auth': '#e74c3c',
  'API': '#9b59b6', 'Frontend': '#f59e0b', 'DevOps': '#06b6d4',
  'Architecture': '#c39bd3', 'Performance': '#ef9f27',
  'Security': '#e24b4a', 'Testing': '#1abc9c', 'Tooling': '#95a5a6',
  'Data': '#3498db', 'Other': '#607d8b',
};

function escapeHtml(s) {
  return String(s == null ? '' : s)
    .replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;').replace(/'/g, '&#39;');
}

function safeHttpUrl(raw) {
  if (!raw || typeof raw !== 'string') return null;
  try {
    const u = new URL(raw);
    return (u.protocol === 'http:' || u.protocol === 'https:') ? u.href : null;
  } catch (_) {
    return null;
  }
}

// Generic SVG-element helper used by the IQ sparklines (and previously the
// wormhole module). Lives at top level so it survives any refactor that
// touches the map module.
function svgEl(name, attrs) {
  const el = document.createElementNS('http://www.w3.org/2000/svg', name);
  if (attrs) for (const k in attrs) el.setAttribute(k, attrs[k]);
  return el;
}

function _hexFromCss(c) { return parseInt(c.slice(1), 16); }
function _lerpHex(a, b, t) {
  const ar = (a >> 16) & 255, ag = (a >> 8) & 255, ab = a & 255;
  const br = (b >> 16) & 255, bg = (b >> 8) & 255, bb = b & 255;
  return ((Math.round(ar + (br - ar) * t) << 16) |
          (Math.round(ag + (bg - ag) * t) << 8) |
           Math.round(ab + (bb - ab) * t));
}
function _topicColorHex(n) {
  const r = n.recall_now != null ? n.recall_now : 0;
  if (r >= 0.7) return _lerpHex(0xef9f27, 0x1d9e75, (r - 0.7) / 0.3);
  return _lerpHex(0xe24b4a, 0xef9f27, r / 0.7);
}
function _topicRadius(n) {
  return Math.max(6, Math.min(22, 6 + (n.stability || 1) * 1.2));
}
function _edgeColor(kind) {
  if (kind === 'implies') return 0x06b6d4;
  if (kind === 'depends_on') return 0xf59e0b;
  if (kind === 'conflicts_with') return 0xe24b4a;
  if (kind === 'part_of') return 0x1d9e75;
  return 0x3d4468;
}

// ── boot ───────────────────────────────────────────────────────────────────
function initSpaceMap() {
  if (!DATA) return;
  if (typeof PIXI === 'undefined') {
    const host = document.getElementById('map-canvas-host');
    if (host) {
      host.innerHTML = '<div style="padding:48px;text-align:center;color:#f59e0b;font-size:13px">Explorer requires PixiJS (CDN unreachable while offline). Dashboard and Review Queue remain available offline.</div>';
    }
    return;
  }
  if (mapInitialised) {
    onMapResize();
    if (pendingProjectFilter !== null) {
      setMapProjectFilter(pendingProjectFilter);
      pendingProjectFilter = null;
    }
    if (pendingWarpTarget) {
      const id = pendingWarpTarget; pendingWarpTarget = null;
      const select = pendingSelectAfterWarp; pendingSelectAfterWarp = false;
      requestAnimationFrame(() => { warpTo(id); if (select) selectGraphNode(id); });
    }
    return;
  }
  mapHost = document.getElementById('map-canvas-host');
  if (!mapHost) return;
  buildMapDataIndices();
  initMapPixi();
  buildStarfield();
  buildWarpHud();
  attachMapInputs();
  // Initial camera: home (user node @ origin) at modest zoom.
  mapCameraK = MAP_INITIAL_K;
  centerCameraOnWorld(0, 0, /*animate=*/false);
  evaluateLod();
  reconcileLiveNodes();
  updateWarpHudActive();
  mapInitialised = true;
  showMapHint();
  if (pendingProjectFilter !== null) {
    setMapProjectFilter(pendingProjectFilter);
    pendingProjectFilter = null;
  }
  if (pendingWarpTarget) {
    const id = pendingWarpTarget; pendingWarpTarget = null;
    const select = pendingSelectAfterWarp; pendingSelectAfterWarp = false;
    requestAnimationFrame(() => { warpTo(id); if (select) selectGraphNode(id); });
  }
}

function buildMapDataIndices() {
  mapNodesById.clear();
  mapAdj.clear();
  for (const n of (DATA.nodes || [])) {
    mapNodesById.set(n.id, n);
    if (!mapAdj.has(n.id)) mapAdj.set(n.id, new Set());
  }
  for (const e of (DATA.edges || [])) {
    const s = typeof e.source === 'object' ? e.source.id : e.source;
    const t = typeof e.target === 'object' ? e.target.id : e.target;
    if (!mapAdj.has(s)) mapAdj.set(s, new Set());
    if (!mapAdj.has(t)) mapAdj.set(t, new Set());
    mapAdj.get(s).add(t); mapAdj.get(t).add(s);
  }
}

function initMapPixi() {
  mapApp = new PIXI.Application({
    backgroundAlpha: 0,
    resizeTo: mapHost,
    antialias: true,
    resolution: window.devicePixelRatio || 1,
    autoDensity: true,
  });
  mapHost.appendChild(mapApp.view);
  mapWorld = new PIXI.Container();
  mapApp.stage.addChild(mapWorld);
  // z-order: starfield (cheap dots, far back) → edges → topic sprites → labels → halos.
  mapStarfieldGfx = new PIXI.Graphics(); mapWorld.addChild(mapStarfieldGfx);
  mapStarfieldGfx.visible = false;
  mapEdgeGfx = new PIXI.Graphics(); mapWorld.addChild(mapEdgeGfx);
  mapNodeLayer = new PIXI.Container(); mapWorld.addChild(mapNodeLayer);
  mapLabelLayer = new PIXI.Container(); mapWorld.addChild(mapLabelLayer);
  mapHaloGfx = new PIXI.Graphics(); mapWorld.addChild(mapHaloGfx);
  mapApp.ticker.add(onTick);
}

// Static dot-render of every topic. Built once at init and on data refresh —
// positions never change, so this never needs to redraw on pan/zoom.
function buildStarfield() {
  if (!mapStarfieldGfx) return;
  mapStarfieldGfx.clear();
  for (const n of (DATA.nodes || [])) {
    if (n.kind === 'domain' || n.kind === 'user') continue;
    if (n.x == null) continue;
    mapStarfieldGfx.beginFill(_topicColorHex(n), 0.85);
    mapStarfieldGfx.drawCircle(n.x, n.y, 3);
    mapStarfieldGfx.endFill();
  }
}

function applyCameraTransform() {
  if (!mapWorld) return;
  mapWorld.position.set(mapCameraX, mapCameraY);
  mapWorld.scale.set(mapCameraK);
}

function centerCameraOnWorld(wx, wy, animate) {
  if (!mapHost) return;
  const tx = mapHost.clientWidth / 2 - wx * mapCameraK;
  const ty = mapHost.clientHeight / 2 - wy * mapCameraK;
  if (animate) warpCamera(tx, ty, mapCameraK);
  else { mapCameraX = tx; mapCameraY = ty; applyCameraTransform(); }
}

function onMapResize() {
  if (!mapApp || !mapHost) return;
  if (mapResizeQueued) return;
  mapResizeQueued = true;
  requestAnimationFrame(() => {
    mapResizeQueued = false;
    mapApp.resize();
    reconcileLiveNodes();
  });
}

// ── ticker: bob + label callouts + edges + halos ──────────────────────────
function onTick() {
  if (!mapNodesById.size || !mapLiveNodes.size) {
    drawMapEdges();
    drawMapHalos();
    return;
  }
  const t = performance.now() / 1000;
  // Cursor-reveal radius for topic labels (world units → screen-px constant).
  const haveCursor = !!mapCursorWorld;
  const labelRadius = MAP_LABEL_REVEAL_PX / mapCameraK;
  const labelR2 = labelRadius * labelRadius;
  const labelOff = MAP_LABEL_OFFSET_PX / mapCameraK;
  for (const [id, sprite] of mapLiveNodes) {
    const n = mapNodesById.get(id);
    if (!n) continue;
    let yOff = 0;
    if (n.kind !== 'domain' && n.kind !== 'user' && n.bob_speed) {
      const amp = mapSearchMatches.has(id) ? MAP_BOB_AMP_MATCH : MAP_BOB_AMP_BASE;
      yOff = Math.sin(t * n.bob_speed * 2 * Math.PI + (n.bob_phase || 0)) * amp;
    }
    sprite.gfx.position.set(n.x, n.y + yOff);

    if (sprite.label) {
      if (n.kind === 'domain' || n.kind === 'user') {
        // Stars + user: label centred on node, always visible (alpha set by
        // applyDimAndHighlight). Bob is zero for these.
        sprite.label.position.set(n.x, n.y);
      } else {
        // Topic: callout label offset radially outward, leader line drawn in
        // mapHaloGfx. Visibility + alpha gated by cursor proximity, with
        // selection / hover / search-match acting as anchors that pin the
        // label even when the cursor wanders away.
        const lx = n.x + sprite.labelDx * labelOff;
        const ly = n.y + yOff + sprite.labelDy * labelOff;
        sprite.label.position.set(lx, ly);
        let reveal = 0;
        const isAnchored = (selectedNode === id) || (mapHoverId === id)
                        || mapSearchMatches.has(id);
        if (isAnchored) {
          reveal = 1;
        } else if (haveCursor) {
          const dx = n.x - mapCursorWorld.x, dy = n.y - mapCursorWorld.y;
          const d2 = dx * dx + dy * dy;
          if (d2 <= labelR2) reveal = 1 - Math.sqrt(d2) / labelRadius;
        }
        sprite.label.visible = reveal > 0.04;
        // Multiply by gfx.alpha so search non-matches and planning-dimmed
        // topics still fade their label even at full reveal.
        sprite.label.alpha = reveal * (sprite.gfx.alpha ?? 1);
        sprite._labelReveal = reveal;        // halo layer reads this for the leader line
      }
    }
  }
  drawMapEdges();
  drawMapHalos();
}

// ── viewport culling ───────────────────────────────────────────────────────
//
// Tiered visibility:
//   tier 0 (inView)  — geometric viewport (with padding)
//   tier 1 (oneHop)  — graph-neighbours of inView
//   tier 2 (twoHop)  — neighbours-of-neighbours (preloaded, drawn invisible)
//
// Each tier is hard-capped. inView candidates exceeding MAP_CAP_INVIEW are
// trimmed by distance to viewport-centre. Stars + user always pass — they're
// cheap and structural.
function computeVisibilityBuckets() {
  const inView = new Set(), oneHop = new Set(), twoHop = new Set();
  if (!mapHost) return { inView, oneHop, twoHop };
  const w = mapHost.clientWidth, h = mapHost.clientHeight;
  const wMinX = (-mapCameraX - MAP_VIEWPORT_PAD) / mapCameraK;
  const wMaxX = (w - mapCameraX + MAP_VIEWPORT_PAD) / mapCameraK;
  const wMinY = (-mapCameraY - MAP_VIEWPORT_PAD) / mapCameraK;
  const wMaxY = (h - mapCameraY + MAP_VIEWPORT_PAD) / mapCameraK;
  const cwx = (w / 2 - mapCameraX) / mapCameraK;
  const cwy = (h / 2 - mapCameraY) / mapCameraK;

  // Stars + user always live (very few, cheap).
  for (const n of DATA.nodes) {
    if (n.x == null) continue;
    if (n.kind === 'domain' || n.kind === 'user') {
      if (n.x >= wMinX && n.x <= wMaxX && n.y >= wMinY && n.y <= wMaxY) inView.add(n.id);
    }
  }

  // Topic candidates inside viewport, ranked by distance to viewport centre.
  const cands = [];
  for (const n of DATA.nodes) {
    if (n.x == null) continue;
    if (n.kind === 'domain' || n.kind === 'user') continue;
    if (n.x >= wMinX && n.x <= wMaxX && n.y >= wMinY && n.y <= wMaxY) {
      const dx = n.x - cwx, dy = n.y - cwy;
      cands.push([dx*dx + dy*dy, n.id]);
    }
  }
  if (cands.length > MAP_CAP_INVIEW) {
    cands.sort((a, b) => a[0] - b[0]);
    cands.length = MAP_CAP_INVIEW;
  }
  for (const [, id] of cands) inView.add(id);

  // 1-hop expansion, capped.
  outer1: for (const id of inView) {
    const adj = mapAdj.get(id); if (!adj) continue;
    for (const nb of adj) {
      if (!inView.has(nb) && !oneHop.has(nb)) {
        oneHop.add(nb);
        if (oneHop.size >= MAP_CAP_1HOP) break outer1;
      }
    }
  }

  // 2-hop expansion, capped.
  outer2: for (const id of oneHop) {
    const adj = mapAdj.get(id); if (!adj) continue;
    for (const nb of adj) {
      if (!inView.has(nb) && !oneHop.has(nb) && !twoHop.has(nb)) {
        twoHop.add(nb);
        if (twoHop.size >= MAP_CAP_2HOP) break outer2;
      }
    }
  }

  return { inView, oneHop, twoHop };
}

function reconcileLiveNodes() {
  // Starfield mode — only stars + user live; topics are batched in mapStarfieldGfx.
  if (mapStarfieldMode) {
    for (const id of [...mapLiveNodes.keys()]) {
      const n = mapNodesById.get(id);
      if (!n || (n.kind !== 'domain' && n.kind !== 'user')) {
        const s = mapLiveNodes.get(id);
        if (s.gfx) s.gfx.destroy();
        if (s.label) s.label.destroy();
        mapLiveNodes.delete(id);
        mapLiveTier.delete(id);
      }
    }
    for (const n of (DATA.nodes || [])) {
      if ((n.kind === 'domain' || n.kind === 'user') && !mapLiveNodes.has(n.id)) {
        mapLiveNodes.set(n.id, createNodeSprite(n));
        mapLiveTier.set(n.id, 0);
      }
    }
    applyDimAndHighlight();
    updateWarpHudActive();
    return;
  }

  const { inView, oneHop, twoHop } = computeVisibilityBuckets();
  const desired = new Set([...inView, ...oneHop, ...twoHop]);
  // Anchor the selected node + its 1-hop neighbours so its edges always have
  // endpoint sprites to draw, even when the camera roams elsewhere.
  if (selectedNode) {
    desired.add(selectedNode);
    const adj = mapAdj.get(selectedNode);
    if (adj) for (const nb of adj) desired.add(nb);
  }
  for (const id of [...mapLiveNodes.keys()]) {
    if (!desired.has(id)) {
      const s = mapLiveNodes.get(id);
      if (s.gfx) s.gfx.destroy();
      if (s.label) s.label.destroy();
      mapLiveNodes.delete(id);
      mapLiveTier.delete(id);
    }
  }
  for (const id of desired) {
    const tier = inView.has(id) ? 0 : oneHop.has(id) ? 1 : 2;
    mapLiveTier.set(id, tier);
    if (!mapLiveNodes.has(id)) {
      const n = mapNodesById.get(id); if (!n) continue;
      mapLiveNodes.set(id, createNodeSprite(n));
    }
  }
  applyDimAndHighlight();
  updateWarpHudActive();
}

function tierAlpha(tier) {
  if (tier === 0) return 1.0;
  if (tier === 1) return 0.55;
  return 0.0;
}

function createNodeSprite(n) {
  const isUser = n.kind === 'user';
  const isDomain = n.kind === 'domain';
  let radius, fillHex, strokeHex, strokeWidth;
  if (isUser) {
    radius = 28; fillHex = 0xF59E0B; strokeHex = 0xF59E0B; strokeWidth = 2;
  } else if (isDomain) {
    radius = 22;
    fillHex = _hexFromCss(DOMAIN_HUE[n.topic] || '#7c9ef3');
    strokeHex = 0x000000; strokeWidth = 0;
  } else {
    radius = _topicRadius(n);
    fillHex = _topicColorHex(n);
    strokeHex = 0x0a0e1a; strokeWidth = 1.2;
  }

  const g = new PIXI.Graphics();
  if (isDomain) {
    g.beginFill(fillHex, 0.16); g.drawCircle(0, 0, radius + 18); g.endFill();
    g.beginFill(fillHex, 0.30); g.drawCircle(0, 0, radius + 8); g.endFill();
  } else if (isUser) {
    g.beginFill(fillHex, 0.20); g.drawCircle(0, 0, radius + 12); g.endFill();
  }
  g.lineStyle(strokeWidth, strokeHex, 1);
  g.beginFill(fillHex);
  g.drawCircle(0, 0, radius);
  g.endFill();
  g.position.set(n.x, n.y);
  g.eventMode = 'static';
  g.cursor = 'pointer';
  g.hitArea = new PIXI.Circle(0, 0, radius + 4);
  g.on('pointerover', () => { mapHoverId = n.id; });
  g.on('pointerout',  () => { if (mapHoverId === n.id) mapHoverId = null; });
  g.on('pointertap', (ev) => {
    const orig = ev.data && ev.data.originalEvent;
    // Chart mode: a plain click on a topic adds (or removes) it from the
    // chart list. Stars + user are not chartable. Shift+click is the power-
    // user shortcut: if chart mode is off, flip it on automatically so the
    // chip column becomes visible alongside the selection.
    if (!isUser && !isDomain) {
      const shiftSelect = orig && orig.shiftKey;
      if (shiftSelect && !mapChartMode) {
        document.getElementById('chart-mode').checked = true;
        toggleChartMode();
      }
      if (mapChartMode || shiftSelect) {
        toggleSelect(n.id);
        return;
      }
    }
    selectGraphNode(n.id);
    if (isDomain) warpToNode(n.id, 0.7);
    else if (!isUser) softWarpIfOffscreen(n.id);
  });
  mapNodeLayer.addChild(g);

  const labelText = isUser ? (DATA.userName || 'You') : n.topic;
  const fontSize = isUser ? 14 : isDomain ? 13 : 11;
  const fontWeight = (isUser || isDomain) ? '700' : '500';
  const fillColor = isUser ? '#0a0e1a' : isDomain ? '#0a0e1a' : '#cbd5e1';
  const txt = new PIXI.Text(labelText, {
    fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif',
    fontSize, fontWeight, fill: fillColor,
  });
  txt.resolution = 2;

  // Stars + user labels stay centred on their node and always visible.
  // Topic labels splay outward from the domain star with a leader line, and
  // only show when the cursor is nearby (handled per-frame in onTick).
  let labelDx = 0, labelDy = 0;
  if (isUser || isDomain) {
    txt.anchor.set(0.5, 0.5);
    txt.position.set(n.x, n.y);
  } else {
    // Outward direction = unit vector from the domain star to this topic.
    // Falls back to "below" if the star can't be located.
    let ux = 0, uy = 1;
    if (n.domain) {
      const star = (DATA.nodes || []).find(d => d.kind === 'domain' && d.topic === n.domain);
      if (star && star.x != null) {
        const vx = n.x - star.x, vy = n.y - star.y;
        const dist = Math.hypot(vx, vy);
        if (dist > 0.1) { ux = vx / dist; uy = vy / dist; }
      }
    }
    // Anchor shifts opposite the outward direction so the line endpoint sits
    // flush against the label's bounding box.
    txt.anchor.set(0.5 - ux * 0.5, 0.5 - uy * 0.5);
    labelDx = ux; labelDy = uy;
    txt.visible = false;             // shown by cursor-reveal in onTick
  }
  mapLabelLayer.addChild(txt);

  return { gfx: g, label: txt, radius, labelDx, labelDy };
}

// ── edges ──────────────────────────────────────────────────────────────────
function drawMapEdges() {
  if (!mapEdgeGfx || !DATA || !DATA.edges) return;
  mapEdgeGfx.clear();
  // Below the edges-LOD threshold edges are unreadable anyway — skip the
  // whole walk for a free perf win on big graphs.
  if (mapCameraK < MAP_LOD_EDGES_K) return;
  // Edges show when EITHER the cursor is on the canvas (proximity reveal)
  // OR a node is selected (its detail panel is open) — selection anchors
  // its connections regardless of where the cursor wandered to.
  const haveCursor = !!mapCursorWorld;
  if (!haveCursor && !selectedNode) return;

  const cx = haveCursor ? mapCursorWorld.x : 0;
  const cy = haveCursor ? mapCursorWorld.y : 0;
  const worldRadius = MAP_EDGE_REVEAL_PX / mapCameraK;
  const r2 = worldRadius * worldRadius;

  // Dash sizes/speed are screen-px → divide by k so they look identical at
  // every zoom. Offset advances over time so dashes flow src → tgt.
  const dashLen = MAP_DASH_LEN_PX / mapCameraK;
  const gapLen  = MAP_DASH_GAP_PX / mapCameraK;
  const dashOffset = (performance.now() / 1000) * (MAP_DASH_SPEED_PX / mapCameraK);

  for (const e of DATA.edges) {
    const sId = typeof e.source === 'object' ? e.source.id : e.source;
    const tId = typeof e.target === 'object' ? e.target.id : e.target;
    const s = mapLiveNodes.get(sId), t = mapLiveNodes.get(tId);
    if (!s || !t) continue;
    const sn = mapNodesById.get(sId), tn = mapNodesById.get(tId);
    if (!sn || !tn) continue;
    if (sn.kind === 'user' || tn.kind === 'user') continue;

    const isSelectedEdge = selectedNode && (sId === selectedNode || tId === selectedNode);
    let reveal;
    if (isSelectedEdge) {
      reveal = 1;                         // selection forces full visibility
    } else if (haveCursor) {
      const dS = (sn.x - cx) ** 2 + (sn.y - cy) ** 2;
      const dT = (tn.x - cx) ** 2 + (tn.y - cy) ** 2;
      const minD2 = Math.min(dS, dT);
      if (minD2 > r2) continue;
      reveal = 1 - Math.sqrt(minD2) / worldRadius;
    } else {
      continue;                           // no cursor + not a selection edge
    }

    const tierMin = Math.min(mapLiveTier.get(sId) ?? 2, mapLiveTier.get(tId) ?? 2);
    let alpha = (tierMin === 0 ? 0.92 : 0.55) * reveal;
    if (mapHoverId && (mapHoverId === sId || mapHoverId === tId)) alpha = Math.max(alpha, 0.95);
    if (isSelectedEdge) alpha = Math.max(alpha, 0.92);
    if (mapSearchQuery && (mapSearchMatches.has(sId) || mapSearchMatches.has(tId)))
      alpha = Math.max(alpha, 0.7);
    if (alpha <= 0.02) continue;

    drawDashedLine(
      mapEdgeGfx, s.gfx.x, s.gfx.y, t.gfx.x, t.gfx.y,
      _edgeColor(e.kind), alpha, Math.max(1.0, (e.strength || 0.5) * 2.0),
      dashLen, gapLen, dashOffset,
    );
  }
}

// Walks a line in dash + gap chunks. Direction unit vector (ux, uy) so each
// dash sits along the segment; `offset` shifts the dash pattern, animated
// from outside the function to make dashes appear to flow src → tgt.
function drawDashedLine(gfx, x1, y1, x2, y2, color, alpha, width, dashLen, gapLen, offset) {
  const dx = x2 - x1, dy = y2 - y1;
  const len = Math.hypot(dx, dy);
  if (len < 1) return;
  const ux = dx / len, uy = dy / len;
  const cycle = dashLen + gapLen;
  if (cycle <= 0) return;
  const off = ((offset % cycle) + cycle) % cycle;
  gfx.lineStyle(width, color, alpha);
  let pos = -off;
  while (pos < len) {
    const a = Math.max(pos, 0);
    const b = Math.min(pos + dashLen, len);
    if (b > a) {
      gfx.moveTo(x1 + ux * a, y1 + uy * a);
      gfx.lineTo(x1 + ux * b, y1 + uy * b);
    }
    pos += cycle;
  }
}

function drawMapHalos() {
  if (!mapHaloGfx) return;
  mapHaloGfx.clear();

  // Leader lines — drawn first so the rings + glows below paint over them.
  // Width is screen-px so it stays consistent with the label scale.
  if (!mapStarfieldMode) {
    const lineW = 1 / mapCameraK;
    for (const [id, sprite] of mapLiveNodes) {
      const reveal = sprite._labelReveal;
      if (!reveal || reveal <= 0.04) continue;
      const n = mapNodesById.get(id);
      if (!n || n.kind === 'domain' || n.kind === 'user') continue;
      mapHaloGfx.lineStyle(lineW, 0x4a5478, 0.65 * reveal);
      // Skip the line through the node interior — start from the rim.
      const r = (sprite.radius || 12);
      const startX = sprite.gfx.x + sprite.labelDx * r;
      const startY = sprite.gfx.y + sprite.labelDy * r;
      mapHaloGfx.moveTo(startX, startY);
      mapHaloGfx.lineTo(sprite.label.x, sprite.label.y);
    }
  }

  // 48h Grace-period indicator ring (sky-blue) so uncalibrated new topics
  // are visually distinct from decaying/fading topics.
  if (!mapStarfieldMode) {
    for (const [id, sprite] of mapLiveNodes) {
      const n = mapNodesById.get(id);
      if (!n || !n.in_grace_period) continue;
      const alpha = (sprite.gfx.alpha ?? 1) * 0.75;
      if (alpha <= 0.1) continue;
      mapHaloGfx.lineStyle(1.5, 0x38bdf8, alpha);
      mapHaloGfx.drawCircle(sprite.gfx.x, sprite.gfx.y, (sprite.radius || 12) + 3);
    }
  }

  if (mapHoverId) {
    const s = mapLiveNodes.get(mapHoverId);
    if (s) {
      mapHaloGfx.lineStyle(2, 0xF59E0B, 0.95);
      mapHaloGfx.drawCircle(s.gfx.x, s.gfx.y, (s.radius || 12) + 4);
    }
  }
  if (selectedNode) {
    const s = mapLiveNodes.get(selectedNode);
    if (s) {
      mapHaloGfx.lineStyle(2.5, 0xF59E0B, 0.9);
      mapHaloGfx.drawCircle(s.gfx.x, s.gfx.y, (s.radius || 12) + 7);
    }
  }
  // Multi-select rings
  if (selectedSet.size) {
    for (const id of selectedSet) {
      const s = mapLiveNodes.get(id); if (!s) continue;
      mapHaloGfx.lineStyle(2, 0xF59E0B, 0.65);
      mapHaloGfx.drawCircle(s.gfx.x, s.gfx.y, (s.radius || 12) + 5);
    }
  }
  // Search-match pulse — works in both modes. In starfield mode the per-topic
  // sprites don't exist, so we draw a filled glow at the world position
  // straight from `mapNodesById` — the only way matches stay visible when
  // zoomed all the way out.
  if (mapSearchQuery && mapSearchMatches.size) {
    const pulse = Math.sin(performance.now() / 280) * 2;
    if (mapStarfieldMode) {
      const r = 9 + pulse;
      for (const id of mapSearchMatches) {
        const n = mapNodesById.get(id); if (!n || n.x == null) continue;
        mapHaloGfx.beginFill(0x7c9ef3, 0.55);
        mapHaloGfx.drawCircle(n.x, n.y, r);
        mapHaloGfx.endFill();
      }
    } else {
      for (const id of mapSearchMatches) {
        const s = mapLiveNodes.get(id); if (!s) continue;
        mapHaloGfx.lineStyle(1.5, 0x7c9ef3, 0.9);
        mapHaloGfx.drawCircle(s.gfx.x, s.gfx.y, (s.radius || 12) + 6 + pulse);
      }
    }
  }
}

function applyDimAndHighlight() {
  for (const [id, sprite] of mapLiveNodes) {
    const tier = mapLiveTier.get(id) ?? 0;
    let alpha = tierAlpha(tier);
    const n = mapNodesById.get(id);
    if (mapSearchQuery) {
      if (mapSearchMatches.has(id)) alpha = 1.0;
      else alpha = Math.min(alpha, 0.16);
    }
    // Project filter — dim every topic that isn't in the chosen repo.
    // Stars + user are structural, never dimmed by this filter.
    if (mapProjectFilter && n && n.kind !== 'domain' && n.kind !== 'user'
        && (n.repo || '') !== mapProjectFilter) {
      alpha = Math.min(alpha, 0.18);
    }
    // Status / grace / frontier filter — spotlight topics matching the chosen bucket.
    if (mapStatusFilter && n && n.kind !== 'domain' && n.kind !== 'user') {
      const r = n.recall_now || 0;
      const frontier = mapStatusFilter === 'frontier' ? buildFrontierMap() : null;
      const matchesStatus =
        (mapStatusFilter === 'frontier' && frontier && frontier.has(n.id)) ||
        (mapStatusFilter === 'due' && r < 0.7) ||
        (mapStatusFilter === 'gap' && r < 0.4) ||
        (mapStatusFilter === 'grace' && !!n.in_grace_period) ||
        (mapStatusFilter === 'known' && r >= 0.6);
      if (!matchesStatus) alpha = Math.min(alpha, 0.16);
    }
    sprite.gfx.alpha = alpha;
    // Star + user labels follow the dim alpha directly. Topic labels are
    // owned by onTick — their alpha = cursor-reveal × this gfx.alpha.
    if (sprite.label && (n && (n.kind === 'domain' || n.kind === 'user'))) {
      sprite.label.alpha = alpha * (tier === 0 ? 1 : 0.7);
    }
  }
}

// ── input ──────────────────────────────────────────────────────────────────
//
// Pan listeners live on `document`, NOT on mapHost — and we never call
// setPointerCapture. Capturing the pointer on the host reroutes every
// subsequent pointer event to it, which means PIXI never sees the pointerup
// on the sprite and `pointertap` is never synthesized — so sprite clicks
// silently die. Listening on document still gives us drag-when-cursor-leaves
// behaviour without stealing events from PIXI sprites.
function attachMapInputs() {
  let pan = null;
  mapHost.addEventListener('pointerdown', (e) => {
    if (mapWarping) return;
    if (e.button !== 0 && e.pointerType !== 'touch') return;  // primary/touch only
    pan = { sx: e.clientX, sy: e.clientY, ix: mapCameraX, iy: mapCameraY, moved: false };
    mapHost.classList.add('panning');
  });
  document.addEventListener('pointermove', (e) => {
    if (!pan) return;
    const dx = e.clientX - pan.sx, dy = e.clientY - pan.sy;
    if (!pan.moved && (dx*dx + dy*dy) > 9) pan.moved = true;
    if (pan.moved) {
      mapCameraX = pan.ix + dx; mapCameraY = pan.iy + dy;
      applyCameraTransform();
      reconcileLiveNodes();
    }
  });
  function endPan(e) {
    // `panStarted` distinguishes a click that began on the canvas-host (where
    // mapHost.pointerdown set `pan`) from a click on an overlay panel (whose
    // pointerdown never reaches mapHost — those bubble through tab-map only).
    // Without this, clicking a card inside the detail panel triggers the
    // empty-canvas branch below and closes the panel mid-interaction.
    const panStarted = !!pan;
    const wasMoving = pan && pan.moved;
    pan = null;
    mapHost.classList.remove('panning');
    if (panStarted && !wasMoving && e && currentTab === 'map' && mapHost) {
      // Click without drag. Sprite hits are handled by their own pointertap.
      // For clicks that miss every sprite, try edge-hit-test next: if the
      // click lands near a drawn edge, warp to the far endpoint (the one
      // farther from camera centre — typically the off-screen end). If
      // neither hits, close the detail panel.
      const rect = mapHost.getBoundingClientRect();
      const inside = e.clientX >= rect.left && e.clientX <= rect.right
                  && e.clientY >= rect.top && e.clientY <= rect.bottom;
      if (inside) {
        const w = screenToWorld(e.clientX, e.clientY);
        if (hitTestWorld(w.x, w.y)) return;       // sprite handler will fire
        const eh = hitTestEdge(w.x, w.y);
        if (eh) {
          const cx = (mapHost.clientWidth / 2 - mapCameraX) / mapCameraK;
          const cy = (mapHost.clientHeight / 2 - mapCameraY) / mapCameraK;
          const dS = (eh.src.x - cx) ** 2 + (eh.src.y - cy) ** 2;
          const dT = (eh.tgt.x - cx) ** 2 + (eh.tgt.y - cy) ** 2;
          const target = dS > dT ? eh.src : eh.tgt;
          warpToNode(target.id, Math.max(mapCameraK, 0.85));
          selectGraphNode(target.id);
          return;
        }
        closeDetailPanel();
      }
    }
  }
  document.addEventListener('pointerup', endPan);
  document.addEventListener('pointercancel', endPan);
  // Track cursor in world space for the edge-reveal effect. Cleared on leave
  // so edges hide entirely when the cursor isn't over the map.
  mapHost.addEventListener('pointermove', (e) => {
    mapCursorWorld = screenToWorld(e.clientX, e.clientY);
  });
  mapHost.addEventListener('pointerleave', () => { mapCursorWorld = null; });
  mapHost.addEventListener('wheel', (e) => {
    e.preventDefault();
    if (mapWarping) return;
    const rect = mapHost.getBoundingClientRect();
    const sx = e.clientX - rect.left, sy = e.clientY - rect.top;
    const wx = (sx - mapCameraX) / mapCameraK;
    const wy = (sy - mapCameraY) / mapCameraK;
    const factor = Math.exp(-e.deltaY * 0.0014);
    let newK = mapCameraK * factor;
    newK = Math.max(MAP_K_MIN, Math.min(MAP_K_MAX, newK));
    mapCameraK = newK;
    mapCameraX = sx - wx * mapCameraK;
    mapCameraY = sy - wy * mapCameraK;
    applyCameraTransform();
    evaluateLod();
    reconcileLiveNodes();
  }, { passive: false });
  window.addEventListener('resize', () => {
    if (currentTab === 'map' && mapInitialised) onMapResize();
  });
}

function screenToWorld(cx, cy) {
  const rect = mapHost.getBoundingClientRect();
  const sx = cx - rect.left, sy = cy - rect.top;
  return { x: (sx - mapCameraX) / mapCameraK, y: (sy - mapCameraY) / mapCameraK };
}
function hitTestWorld(wx, wy) {
  let best = null, bestD = Infinity;
  for (const [id, s] of mapLiveNodes) {
    const r = (s.radius || 12) + 4;
    const dx = wx - s.gfx.x, dy = wy - s.gfx.y, d2 = dx*dx + dy*dy;
    if (d2 < r*r && d2 < bestD) { bestD = d2; best = id; }
  }
  return best;
}

// Edge hit-test — used when a click misses every node sprite. Threshold is
// scale-aware (12 screen-px → world-units) so it stays clickable at any zoom.
// Skipped below the edges-LOD threshold, since invisible edges shouldn't
// catch clicks.
function hitTestEdge(wx, wy) {
  if (mapCameraK < MAP_LOD_EDGES_K) return null;
  const threshold = 12 / mapCameraK;
  let best = null, bestD = threshold;
  for (const e of (DATA.edges || [])) {
    const sId = typeof e.source === 'object' ? e.source.id : e.source;
    const tId = typeof e.target === 'object' ? e.target.id : e.target;
    const sn = mapNodesById.get(sId), tn = mapNodesById.get(tId);
    if (!sn || !tn) continue;
    if (sn.kind === 'user' || tn.kind === 'user') continue;  // hidden, not clickable
    if (sn.x == null || tn.x == null) continue;
    const d = pointToSegmentDist(wx, wy, sn.x, sn.y, tn.x, tn.y);
    if (d < bestD) { bestD = d; best = { edge: e, src: sn, tgt: tn }; }
  }
  return best;
}

function pointToSegmentDist(px, py, x1, y1, x2, y2) {
  const dx = x2 - x1, dy = y2 - y1;
  const len2 = dx*dx + dy*dy;
  if (len2 === 0) return Math.hypot(px - x1, py - y1);
  let t = ((px - x1) * dx + (py - y1) * dy) / len2;
  t = Math.max(0, Math.min(1, t));
  return Math.hypot(px - (x1 + t * dx), py - (y1 + t * dy));
}

// ── warp HUD ───────────────────────────────────────────────────────────────
function buildWarpHud() {
  const stars = document.getElementById('warp-stars');
  if (!stars) return;
  stars.innerHTML = '';
  mapStarBtns.clear();
  const domainNodes = (DATA.nodes || []).filter(n => n.kind === 'domain');
  domainNodes.sort((a, b) => a.topic.localeCompare(b.topic));
  for (const d of domainNodes) {
    const btn = document.createElement('button');
    btn.className = 'warp-btn';
    btn.style.setProperty('--star-color', DOMAIN_HUE[d.topic] || '#7c9ef3');
    btn.innerHTML = `<span class="warp-dot"></span><span>${escapeHtml(d.topic)}</span>`;
    btn.title = `Warp to the ${d.topic} system`;
    btn.onclick = () => warpToNode(d.id, 0.7);
    stars.appendChild(btn);
    mapStarBtns.set(d.topic, btn);
  }
  // Disable back button if history empty.
  const back = document.getElementById('warp-back-btn');
  if (back) back.disabled = mapWarpHistory.length === 0;
  // Populate project filter options. Reuses DATA.projects keys (the same
  // source the queue/sessions tabs use), sorted alphabetically.
  const sel = document.getElementById('map-project-filter');
  if (sel) {
    const projects = Object.keys(DATA.projects || {}).sort();
    sel.innerHTML = '<option value="">All projects</option>'
      + projects.map(r => `<option value="${escapeHtml(r)}">${escapeHtml(r)}</option>`).join('');
    sel.value = mapProjectFilter || '';
    sel.classList.toggle('active', !!mapProjectFilter);
  }
  const statusSel = document.getElementById('map-status-filter');
  if (statusSel) {
    statusSel.value = mapStatusFilter || '';
    statusSel.classList.toggle('active', !!mapStatusFilter);
  }
}

// Project filter — when set, topics whose `repo` doesn't match dim out via
// applyDimAndHighlight. Stars + user always stay full opacity.
function setMapProjectFilter(value) {
  mapProjectFilter = value || '';
  const sel = document.getElementById('map-project-filter');
  if (sel) {
    sel.value = mapProjectFilter;
    sel.classList.toggle('active', !!mapProjectFilter);
  }
  applyDimAndHighlight();
}

function setMapStatusFilter(value) {
  mapStatusFilter = value || '';
  const sel = document.getElementById('map-status-filter');
  if (sel) {
    sel.value = mapStatusFilter;
    sel.classList.toggle('active', !!mapStatusFilter);
  }
  applyDimAndHighlight();
}

function updateWarpHudActive() {
  if (!mapHost || !mapStarBtns.size) return;
  const cw = mapHost.clientWidth / 2, ch = mapHost.clientHeight / 2;
  const wx = (cw - mapCameraX) / mapCameraK;
  const wy = (ch - mapCameraY) / mapCameraK;
  let best = null, bestD = Infinity;
  for (const n of (DATA.nodes || [])) {
    if (n.kind !== 'domain' || n.x == null) continue;
    const dx = wx - n.x, dy = wy - n.y, d2 = dx*dx + dy*dy;
    if (d2 < bestD) { bestD = d2; best = n; }
  }
  // "active" only when reasonably close to a star (else camera is in open space).
  const close = best && bestD < 600 * 600;
  for (const [topic, btn] of mapStarBtns) {
    btn.classList.toggle('active', !!(close && best && best.topic === topic));
  }
  const back = document.getElementById('warp-back-btn');
  if (back) back.disabled = mapWarpHistory.length === 0;
}

// ── warp animation ────────────────────────────────────────────────────────
function warpToNode(id, finalK) {
  const n = mapNodesById.get(id); if (!n || n.x == null) return;
  const w = mapHost.clientWidth, h = mapHost.clientHeight;
  const k = finalK != null ? finalK : Math.max(0.7, mapCameraK);
  const tx = w / 2 - n.x * k;
  const ty = h / 2 - n.y * k;
  warpCamera(tx, ty, k);
}

// Bring a node into view at the *current* zoom — no zoom change, no history
// push, no streak overlay. Used after clicking an off-screen topic so the
// user can still locate the selection while the detail panel is open.
function softWarpIfOffscreen(id) {
  const n = mapNodesById.get(id); if (!n || n.x == null || !mapHost) return;
  const w = mapHost.clientWidth, h = mapHost.clientHeight;
  const sx = n.x * mapCameraK + mapCameraX;
  const sy = n.y * mapCameraK + mapCameraY;
  // Reserve the right ~280px for the open detail panel so the node lands in
  // the still-visible area.
  const panelReserve = 380;       // matches #detail-panel width (+ a few px breathing room)
  const margin = 60;
  const okX = sx >= margin && sx <= w - panelReserve;
  const okY = sy >= margin && sy <= h - margin;
  if (okX && okY) return;
  // Re-centre the visible window (excluding the panel reserve) on the node.
  const visibleCx = (w - panelReserve) / 2;
  const tx = visibleCx - n.x * mapCameraK;
  const ty = h / 2 - n.y * mapCameraK;
  warpCamera(tx, ty, mapCameraK);
}
function warpHome() {
  const u = (DATA.nodes || []).find(n => n.kind === 'user');
  if (u) warpToNode(u.id, 0.6);
}
function warpTo(id) { warpToNode(id, 0.95); }

// Triggered by edge-list rows in the detail panel: warp + reopen the panel
// for the neighbour. Stays on the map tab; preserves spatial context.
function warpFromPanel(id) {
  if (!id) return;
  warpToNode(id, Math.max(mapCameraK, 0.95));
  selectGraphNode(id);
}
function warpBack() {
  if (mapWarping || mapWarpHistory.length === 0) return;
  const prev = mapWarpHistory.pop();
  warpCamera(prev.x, prev.y, prev.k, /*pushHistory=*/false);
  updateWarpHudActive();
}

function warpCamera(targetX, targetY, targetK, pushHistory) {
  if (mapWarping) return;
  if (pushHistory !== false) {
    mapWarpHistory.push({ x: mapCameraX, y: mapCameraY, k: mapCameraK });
    if (mapWarpHistory.length > 20) mapWarpHistory.shift();
  }
  mapWarping = true;
  mapHost.classList.add('warping');
  showWarpStreak(true);
  const x0 = mapCameraX, y0 = mapCameraY, k0 = mapCameraK;
  const t0 = performance.now();
  function step(now) {
    let p = (now - t0) / MAP_WARP_MS; if (p > 1) p = 1;
    const e = p < 0.5 ? 4*p*p*p : 1 - Math.pow(-2*p+2, 3)/2;
    mapCameraX = x0 + (targetX - x0) * e;
    mapCameraY = y0 + (targetY - y0) * e;
    mapCameraK = k0 + (targetK - k0) * e;
    applyCameraTransform();
    evaluateLod();
    if (p < 1) requestAnimationFrame(step);
    else {
      mapWarping = false;
      mapHost.classList.remove('warping');
      showWarpStreak(false);
      reconcileLiveNodes();
      updateWarpHudActive();
    }
  }
  requestAnimationFrame(step);
  // Mid-flight reconcile so the destination's neighbourhood is loaded
  // by the time the camera arrives.
  setTimeout(() => { if (mapWarping) reconcileLiveNodes(); }, MAP_WARP_MS / 2);
}

function showWarpStreak(on) {
  let el = document.getElementById('map-warp-streak');
  if (!el) {
    el = document.createElement('div'); el.id = 'map-warp-streak'; el.className = 'warp-streak';
    mapHost.appendChild(el);
  }
  el.classList.toggle('on', !!on);
}

function showMapHint() {
  const hint = document.getElementById('map-hint');
  if (!hint) return;
  hint.classList.add('visible');
  clearTimeout(mapHintTimer);
  mapHintTimer = setTimeout(() => hint.classList.remove('visible'), 2800);
}

// ── search ────────────────────────────────────────────────────────────────
function onMapSearch() {
  const q = (document.getElementById('map-search').value || '').trim().toLowerCase();
  mapSearchQuery = q;
  mapSearchMatches.clear();
  const results = document.getElementById('map-results');
  if (!q) {
    results.innerHTML = ''; results.classList.remove('open');
    applyDimAndHighlight(); return;
  }
  const allCandidates = (DATA?.nodes || [])
    .filter(n => n.kind !== 'domain' && n.kind !== 'user')
    .filter(n => {
      const topic = (n.topic || '').toLowerCase();
      const desc  = (n.description || '').toLowerCase();
      const dom   = (n.domain || '').toLowerCase();
      const repo  = (n.repo || '').toLowerCase();
      return topic.includes(q) || desc.includes(q) || dom.includes(q) || repo.includes(q);
    });
  // Rank topic matches ahead of description/domain/repo matches
  allCandidates.sort((a, b) => {
    const at = (a.topic || '').toLowerCase().includes(q) ? 0 : 1;
    const bt = (b.topic || '').toLowerCase().includes(q) ? 0 : 1;
    if (at !== bt) return at - bt;
    return (a.topic || '').localeCompare(b.topic || '');
  });
  for (const m of allCandidates) mapSearchMatches.add(m.id);
  const matches = allCandidates.slice(0, 12);
  if (matches.length === 0) {
    results.innerHTML = '<div class="no-match">no matches</div>';
    results.classList.add('open');
  } else {
    results.innerHTML = matches.map(n => {
      const grace = n.in_grace_period ? ' · <span style="color:#38bdf8">⏳ new</span>' : '';
      return `<div class="search-hit" data-id="${escapeHtml(n.id)}">
        <span class="hit-title">${escapeHtml(n.topic)}</span>
        <span class="hit-sub">${escapeHtml(n.domain || 'Other')} · ${escapeHtml(n.repo || '—')} · ${Math.round((n.recall_now||0)*100)}%${grace}</span>
      </div>`;
    }).join('');
    results.classList.add('open');
    results.querySelectorAll('.search-hit').forEach(el => {
      el.addEventListener('click', () => {
        results.classList.remove('open');
        const id = el.dataset.id;
        warpTo(id);
        selectGraphNode(id);
      });
    });
  }
  applyDimAndHighlight();
  reconcileLiveNodes();
}

// ── chart mode ────────────────────────────────────────────────────────────
//
// Toggle on, then explore the galaxy and click topics — each click adds the
// topic to a chip list in the HUD instead of opening its detail panel. When
// you've gathered the set you want to drill, click the Quiz button to launch
// a multi-topic quiz with one question per topic. Toggle off to return to
// the default click-opens-detail behaviour.
function toggleChartMode() {
  mapChartMode = document.getElementById('chart-mode').checked;
  document.getElementById('chart-toggle').classList.toggle('active', mapChartMode);
  if (!mapChartMode) {
    selectedSet.clear();             // leaving chart mode clears any pending picks
  }
  renderChartChips();
}

function renderChartChips() {
  const list = document.getElementById('chart-list');
  const btn  = document.getElementById('chart-quiz-btn');
  const teachBtn = document.getElementById('chart-teach-btn');
  const feynmanBtn = document.getElementById('chart-feynman-btn');
  const sep  = document.getElementById('chart-sep');
  const count = document.getElementById('chart-quiz-count');
  if (!list || !btn) return;
  list.innerHTML = '';
  const visible = mapChartMode && selectedSet.size > 0;
  list.classList.toggle('visible', visible);
  if (!visible) {
    btn.style.display = 'none';
    if (teachBtn) teachBtn.style.display = 'none';
    if (feynmanBtn) feynmanBtn.style.display = 'none';
    if (sep) sep.style.display = 'none';
    drawMapHalos();
    return;
  }
  for (const id of selectedSet) {
    const n = mapNodesById.get(id) || (DATA.nodes || []).find(x => x.id === id);
    if (!n) continue;
    const chip = document.createElement('div');
    chip.className = 'chart-chip';
    chip.innerHTML = `<span class="chart-chip-label" title="Open in Explorer">${escapeHtml(n.topic)}</span>
      <button class="chart-chip-x" title="Remove from chart">×</button>`;
    chip.querySelector('.chart-chip-label').onclick = () => {
      warpToNode(id);
      selectGraphNode(id);
    };
    chip.querySelector('.chart-chip-x').onclick = (e) => {
      e.stopPropagation();
      selectedSet.delete(id);
      renderChartChips();
    };
    list.appendChild(chip);
  }
  count.textContent = selectedSet.size;
  btn.style.display = '';
  if (teachBtn) teachBtn.style.display = '';
  if (feynmanBtn) feynmanBtn.style.display = '';
  if (sep) sep.style.display = '';
  drawMapHalos();
}

function quizChartedTopics() {
  if (selectedSet.size === 0) return;
  const ids = [...selectedSet];
  startQuizNodes(ids);
}

function copyChartedAgentPrompt(mode, btn) {
  if (selectedSet.size === 0) return;
  const names = [...selectedSet]
    .map(id => (mapNodesById.get(id) || (DATA.nodes || []).find(x => x.id === id))?.topic)
    .filter(Boolean);
  if (names.length) copyAgentPrompt(mode, names, btn);
}

// ── data refresh hook ─────────────────────────────────────────────────────
function mapOnDataRefresh() {
  if (!mapInitialised) return;
  buildMapDataIndices();
  for (const id of [...mapLiveNodes.keys()]) {
    const s = mapLiveNodes.get(id);
    if (s.gfx) s.gfx.destroy();
    if (s.label) s.label.destroy();
  }
  mapLiveNodes.clear(); mapLiveTier.clear();
  buildStarfield();
  buildWarpHud();
  evaluateLod();
  reconcileLiveNodes();
  updateWarpHudActive();
}

// ── LOD: starfield mode + label/edge thresholds ───────────────────────────
//
// Below MAP_LOD_STARFIELD_IN we render every topic as a single batched dot in
// `mapStarfieldGfx` and tear down per-topic sprites. This keeps RAM flat
// regardless of how zoomed-out the user goes — the cost of the starfield is
// one Graphics draw built once at init, not per-frame.
//
// Hysteresis: enter starfield at IN, leave at OUT.
function evaluateLod() {
  let nextStarfield = mapStarfieldMode;
  if (mapCameraK <= MAP_LOD_STARFIELD_IN) nextStarfield = true;
  else if (mapCameraK >= MAP_LOD_STARFIELD_OUT) nextStarfield = false;
  if (nextStarfield !== mapStarfieldMode) {
    mapStarfieldMode = nextStarfield;
    if (mapStarfieldGfx) mapStarfieldGfx.visible = mapStarfieldMode;
    if (mapStarfieldMode) {
      // Drop every topic sprite — only stars + user keep their full graphics.
      for (const id of [...mapLiveNodes.keys()]) {
        const n = mapNodesById.get(id);
        if (n && n.kind !== 'domain' && n.kind !== 'user') {
          const s = mapLiveNodes.get(id);
            if (s.gfx) s.gfx.destroy();
          if (s.label) s.label.destroy();
          mapLiveNodes.delete(id);
          mapLiveTier.delete(id);
        }
      }
    }
  }
  // Topic-label visibility (and ticker swap) is owned by the per-frame loop
  // in onTick — see the labels-allowed branch there.
}

// ── selection helpers (shared with the chart-mode HUD chip list) ─────────
function toggleSelect(id) {
  if (selectedSet.has(id)) selectedSet.delete(id);
  else selectedSet.add(id);
  if (typeof renderChartChips === 'function') renderChartChips();
}
function clearSelection() {
  selectedSet.clear();
  if (typeof renderChartChips === 'function') renderChartChips();
}

// ── Detail panel
function selectGraphNode(id) {
  selectedNode = id;
  const n = DATA.nodes.find(n=>n.id===id);
  if (!n) return;
  // Anchor the selection's neighbourhood so its edges have sprites to draw.
  // Safe to call when the map module isn't initialised — it's a no-op then.
  if (typeof reconcileLiveNodes === 'function' && mapInitialised) reconcileLiveNodes();
  if (n.kind==='domain') { openTaxPanel(n); return; }
  openDetailPanel(n);
}

// ── Goal-Directed Pathfinder (ADR 0012): Known → Target ──────────────────────
// Finds up to `maxPaths` weighted shortest paths from distinct Known anchors
// (recall_now >= 0.60) to `targetId` over DATA.edges.
function findLearningPaths(targetId, maxPaths = 3) {
  if (!DATA || !DATA.nodes || !DATA.edges) return [];
  const byId = new Map();
  for (const n of DATA.nodes) {
    if (n.kind !== 'domain' && n.kind !== 'user') byId.set(n.id, n);
  }
  if (!byId.has(targetId)) return [];

  // Build undirected adjacency weighted by edge kind & stepping-stone recall.
  const adj = new Map();
  for (const e of DATA.edges) {
    const sId = typeof e.source === 'object' ? e.source.id : e.source;
    const tId = typeof e.target === 'object' ? e.target.id : e.target;
    if (!byId.has(sId) || !byId.has(tId) || sId === tId) continue;
    const kindWeight =
      (e.kind === 'depends_on' || e.kind === 'part_of') ? 0.85 :
      (e.kind === 'implies') ? 1.1 : 1.3;
    if (!adj.has(sId)) adj.set(sId, []);
    if (!adj.has(tId)) adj.set(tId, []);
    adj.get(sId).push({ to: tId, w: kindWeight, kind: e.kind });
    adj.get(tId).push({ to: sId, w: kindWeight, kind: e.kind });
  }

  const usedAnchors = new Set();
  const paths = [];

  for (let p = 0; p < maxPaths; p++) {
    // Dijkstra backwards from targetId until we hit an unused Known anchor.
    const dist = new Map([[targetId, 0]]);
    const prev = new Map();
    const visited = new Set();
    let bestAnchor = null;
    let bestDist = Infinity;

    while (true) {
      let u = null, uDist = Infinity;
      for (const [id, d] of dist.entries()) {
        if (!visited.has(id) && d < uDist) { u = id; uDist = d; }
      }
      if (!u || uDist >= bestDist) break;
      visited.add(u);

      const node = byId.get(u);
      if (u !== targetId && (node.recall_now || 0) >= 0.6 && !usedAnchors.has(u)) {
        bestAnchor = u;
        bestDist = uDist;
        break;
      }

      for (const edge of (adj.get(u) || [])) {
        if (visited.has(edge.to)) continue;
        const peer = byId.get(edge.to);
        // Favor higher-recall stepping stones so the route climbs smoothly.
        const stepCost = edge.w + (1.2 - Math.min(1, peer.recall_now || 0)) * 0.5;
        const alt = uDist + stepCost;
        if (alt < (dist.get(edge.to) ?? Infinity)) {
          dist.set(edge.to, alt);
          prev.set(edge.to, u);
        }
      }
    }

    if (!bestAnchor) break;
    usedAnchors.add(bestAnchor);
    // Reconstruct Known Anchor -> ... -> targetId
    const chain = [];
    let cur = bestAnchor;
    while (cur) {
      chain.push(byId.get(cur));
      if (cur === targetId) break;
      cur = prev.get(cur);
    }
    if (chain.length >= 2 && chain[chain.length - 1].id === targetId) {
      paths.push(chain);
    }
  }
  return paths;
}

let activeDetailPaths = [];
let activeDetailPathIdx = 0;

function renderPathfinderHtml(n) {
  const r = n.recall_now || 0;
  if (r >= 0.6) {
    return `<div class="path-box">
      <p class="panel-label" style="margin-top:0">🧭 Path from Known</p>
      <p style="font-size:11px;color:#1d9e75;margin:4px 0 0">You already own this (${Math.round(r * 100)}% recall) — try <b>Feynman</b> below to stress-test it without jargon.</p>
    </div>`;
  }
  activeDetailPaths = findLearningPaths(n.id, 3);
  activeDetailPathIdx = 0;
  if (!activeDetailPaths.length) {
    return `<div class="path-box">
      <p class="panel-label" style="margin-top:0">🧭 Path from Known</p>
      <p style="font-size:11px;color:#8892a4;margin:4px 0">No path in your PKG connects what you already know (≥ 60%) to this topic yet.</p>
      <div class="path-actions">
        <button class="path-act-btn" data-action="agent-socratic" data-topic="${escapeHtml(n.topic)}">Bridge in Agent (Socratic)</button>
      </div>
    </div>`;
  }
  return `<div class="path-box" id="pathfinder-box">${buildPathfinderInner(0)}</div>`;
}

function buildPathfinderInner(idx) {
  const chain = activeDetailPaths[idx] || activeDetailPaths[0];
  if (!chain) return '';
  const tabs = activeDetailPaths.length > 1
    ? `<div class="path-tabs">${activeDetailPaths.map((ch, i) =>
        `<button class="path-tab ${i === idx ? 'active' : ''}" data-action="path-select" data-path-idx="${i}" title="Start from ${escapeHtml(ch[0].topic)}">${i === 0 ? 'Primary' : `Alt ${i}`} (${ch.length - 1} hop${ch.length - 1 === 1 ? '' : 's'})</button>`
      ).join('')}</div>`
    : '';
  // Identify bottleneck step (lowest recall intermediate or target)
  const studySteps = chain.slice(1);
  let bottleneckId = null;
  let minR = 1;
  for (const s of studySteps) {
    if ((s.recall_now || 0) < minR) { minR = s.recall_now || 0; bottleneckId = s.id; }
  }
  const stepsHtml = chain.map((s, i) => {
    const pct = Math.round((s.recall_now || 0) * 100);
    const isAnchor = i === 0;
    const isTarget = i === chain.length - 1;
    const isBottleneck = !isAnchor && studySteps.length > 1 && s.id === bottleneckId && pct < 35;
    const badge = isAnchor ? '✓ Known' : isTarget ? '🎯 Target' : isBottleneck ? '⚠ Bottleneck' : `Step ${i}`;
    return `<button class="path-step ${isAnchor ? 'anchor' : ''} ${isBottleneck ? 'bottleneck' : ''}" data-action="warp-node" data-node-id="${escapeHtml(s.id)}" title="Open ${escapeHtml(s.topic)}">
      <span>${escapeHtml(badge)} · ${escapeHtml(s.topic)}</span>
      <span style="color:${pct >= 60 ? '#1d9e75' : pct >= 35 ? '#e6a817' : '#e74c3c'}">${pct}%</span>
    </button>`;
  }).join('');
  return `<p class="panel-label" style="margin-top:0">🧭 Path from Known (${chain.length - 1} step${chain.length - 1 === 1 ? '' : 's'})</p>
    ${tabs}
    <div class="path-steps">${stepsHtml}</div>
    <div class="path-actions">
      <button class="path-act-btn" data-action="path-chart">📍 Chart on Map</button>
      <button class="path-act-btn" data-action="path-flashcards">Flashcards</button>
      <button class="path-act-btn" data-action="path-socratic">Socratic Path</button>
      <button class="path-act-btn" data-action="path-feynman">Feynman Path</button>
    </div>`;
}

function loadActivePathToMapChart() {
  const chain = activeDetailPaths[activeDetailPathIdx];
  if (!chain) return;
  selectedSet.clear();
  for (const s of chain.slice(1)) selectedSet.add(s.id);
  const cb = document.getElementById('chart-mode');
  if (cb && !cb.checked) { cb.checked = true; toggleChartMode(); }
  else renderChartChips();
  switchTab('map');
}

function openDetailPanel(n) {
  const r = n.recall_now||0;
  const rPct = Math.round(r*100);
  const rColor = r>=.7?'#1d9e75':r>=.4?'#e6a817':'#e74c3c';
  const reviews = (n.reviews||[]).slice(-3).reverse();
  const revHTML = reviews.map(rv=>`
    <div style="border-top:1px solid #1e2340;margin-top:6px;padding-top:6px">
      <span style="color:#555e7a;font-size:10px">${escapeHtml(rv.date)}</span>
      <span style="margin-left:8px;font-size:10px;color:${rv.score>=.8?'#1d9e75':rv.score>=.5?'#e6a817':'#e74c3c'}">${escapeHtml(scoreLabel(rv.score))}</span>
    </div>`).join('');

  const projectsLine = (n.repos && n.repos.length > 1)
    ? `<p class="panel-label">Projects</p><p class="panel-value" style="font-size:11px">${escapeHtml(n.repos.join(', '))}</p>`
    : `<p class="panel-label">Project</p><p class="panel-value">${escapeHtml(n.repo||'—')}</p>`;

  // Connections — every edge incident to this topic, hiding user/domain
  // spokes. Each row warps the camera to the neighbour and reopens the
  // detail panel for it.
  const connections = (DATA.edges || [])
    .map(e => {
      const sId = typeof e.source === 'object' ? e.source.id : e.source;
      const tId = typeof e.target === 'object' ? e.target.id : e.target;
      let other = null, dir = null;
      if (sId === n.id) { other = tId; dir = 'out'; }
      else if (tId === n.id) { other = sId; dir = 'in'; }
      else return null;
      const o = DATA.nodes.find(x => x.id === other);
      if (!o || o.kind === 'user' || o.kind === 'domain') return null;
      return { edge: e, other: o, dir };
    })
    .filter(Boolean)
    .sort((a, b) => (b.edge.strength || 0) - (a.edge.strength || 0));

  const connHTML = connections.length === 0
    ? `<p class="panel-label">Connections</p>
       <p style="font-size:11px;color:#555e7a;margin-top:4px">No connections yet — extraction passes haven't linked this topic to others.</p>`
    : `<p class="panel-label">Connections (${connections.length})</p>
       <div class="conn-list">${
         connections.map(c => {
           const arrow = c.dir === 'out' ? '→' : '←';
           const kind = (c.edge.kind || '').replace(/_/g, ' ');
           const desc = c.edge.description ? `<span class="conn-desc">${escapeHtml(c.edge.description)}</span>` : '';
           return `<button class="conn-row" data-action="warp-node" data-node-id="${escapeHtml(c.other.id)}" title="Warp to ${escapeHtml(c.other.topic)}">
             <span class="conn-kind k-${escapeHtml(c.edge.kind)}">${escapeHtml(kind)}</span>
             <span class="conn-arrow">${arrow}</span>
             <span class="conn-topic">${escapeHtml(c.other.topic)}</span>
             ${desc}
           </button>`;
         }).join('')
       }</div>`;
  // User's Own Words First (ADR 0011): collect real answers the user themselves
  // spoke or wrote, and show them front-and-center while tucking AI prose away.
  const userAnswers = (n.reviews || [])
    .filter(rv => rv.answer && rv.answer.trim() && rv.answer.trim() !== '[explained]');
  const latestUserAnswer = userAnswers.length ? userAnswers[userAnswers.length - 1] : null;
  const userWordsHtml = latestUserAnswer
    ? `<p class="panel-label">Your words</p>
       <div class="user-words-box">
         <div class="user-words-meta"><span>${escapeHtml((latestUserAnswer.date || '').slice(0, 10))}</span><span>${escapeHtml(scoreLabel(latestUserAnswer.score))}</span></div>
         <div>${escapeHtml(latestUserAnswer.answer)}</div>
       </div>`
    : `<p class="panel-label">Your words</p>
       <p style="font-size:11px;color:#555e7a;margin:4px 0 6px">No answer in your own words yet — hold 🎤 on a card or use <b>Feynman</b> below.</p>`;
  const rockySummaryHtml = n.description
    ? `<details class="ref-details"><summary>Show Rocky's summary ▸</summary><div style="color:#8892a4;font-size:11px;line-height:1.45">${escapeHtml(n.description)}</div></details>`
    : '';
  const pathfinderHtml = renderPathfinderHtml(n);

  const bankHeader = `<p class="panel-label" style="display:flex;align-items:center;justify-content:space-between">
      <span>Question Bank ${n.question_bank ? `(${n.question_bank.length})` : ''}</span>
    </p>`;
  const bankHTML = (n.question_bank && n.question_bank.length)
    ? bankHeader +
      n.question_bank.map((q, idx) => {
        const prevForQ = userAnswers.slice().reverse().find(rv => rv.question === q.question);
        const hasStrongOwnAnswer = !!(prevForQ && (prevForQ.score || 0) >= 0.65);
        const prevFbHtml = (prevForQ && prevForQ.feedback && prevForQ.feedback.trim())
          ? `<div style="margin-top:4px;color:#8892a4;font-size:10px"><b>Rocky:</b> ${escapeHtml(prevForQ.feedback)}</div>`
          : '';
        const prevAnsHtml = prevForQ
          ? `<div class="user-words-box" style="margin-top:0"><div class="user-words-meta"><span>Your last answer</span><span>${escapeHtml(scoreLabel(prevForQ.score))}</span></div><div>${escapeHtml(prevForQ.answer)}</div>${prevFbHtml}</div>`
          : '';
        return `<div class="bank-flip" onclick="this.classList.toggle('flipped')">
        <button class="bank-x" title="Remove this question (with optional reason)" onclick="bankDeleteOpen(event, this)" data-node-id="${escapeHtml(n.id)}" data-q-idx="${idx}">×</button>
        <div class="bank-flip-inner">
          <div class="bank-face bank-q">
            ${escapeHtml(q.question)}
            <span class="bank-hint">tap to flip · or hold 🎤 for spoken self-check</span>
            <button class="bank-mic" title="Hold to speak your answer · release to transcribe + flip for self-check"
              data-node-id="${escapeHtml(n.id)}" data-q-idx="${idx}"
              onmousedown="bankMicStart(event, this)" onmouseup="bankMicStop(event, this)"
              onmouseleave="bankMicStop(event, this)"
              ontouchstart="bankMicStart(event, this)" ontouchend="bankMicStop(event, this)"
              onclick="event.stopPropagation()">🎤</button>
          </div>
          <div class="bank-face bank-back">
            <div class="bank-eval" style="display:none"></div>
            ${prevAnsHtml}
            <details class="ref-details" ${hasStrongOwnAnswer ? '' : 'open'} onclick="event.stopPropagation()">
              <summary>Show reference answer ▸</summary>
              <div class="bank-a">${escapeHtml(q.answer)}</div>
              ${q.clue ? `<div class="bank-clue">${escapeHtml(q.clue)}</div>` : ''}
            </details>
            <div class="bank-score-row">
              <button class="bank-score-btn" data-score="0.15" data-node-id="${escapeHtml(n.id)}" data-q-idx="${idx}" title="Don't know" onclick="bankScore(event, this)">✗</button>
              <button class="bank-score-btn" data-score="0.5" data-node-id="${escapeHtml(n.id)}" data-q-idx="${idx}" title="Partly" onclick="bankScore(event, this)">~</button>
              <button class="bank-score-btn" data-score="0.85" data-node-id="${escapeHtml(n.id)}" data-q-idx="${idx}" title="Know it" onclick="bankScore(event, this)">✓</button>
              <button class="bank-score-btn" data-score="1.0" data-node-id="${escapeHtml(n.id)}" data-q-idx="${idx}" title="Mastered" onclick="bankScore(event, this)">★</button>
            </div>
            <div class="bank-score-feedback"></div>
            ${renderTeachRow(n.id, idx)}
          </div>
        </div>
      </div>`;
      }).join('')
    : bankHeader + `<p style="font-size:11px;color:#555e7a;margin-top:6px">No questions yet — use <b>Socratic</b> or <b>Feynman</b> below to study and add cards.</p>`;
  // "Last updated" = last_encountered (most recent commit / conversation
  // touch). Falls back to last_reviewed when the topic has only ever been
  // touched via reviews.
  const lastUpdated = n.last_encountered || n.last_reviewed || n.created_at || '';
  const lastUpdatedRel = relTime(lastUpdated);
  const lastUpdatedLine = lastUpdated
    ? `<p class="panel-label">Last updated</p>
       <p class="panel-value" style="font-size:11px"><span title="${escapeHtml(lastUpdated)}">${escapeHtml(lastUpdated)}</span>${lastUpdatedRel ? ` <span style="color:#555e7a">· ${escapeHtml(lastUpdatedRel)}</span>` : ''}</p>`
    : '';
  const fbIcons = renderFeedbackWidget();
  const gracePill = n.in_grace_period
    ? `<div class="panel-grace-pill" title="Newly extracted topic (&lt; 48h old, 0 reviews). Quizzable now, but excluded from Rocky IQ decay until your first review or 48h elapse.">⏳ 48h grace period · excluded from Rocky IQ decay until first review</div>`
    : '';
  document.getElementById('detail-content').innerHTML = `
    <p class="panel-h">${escapeHtml(n.topic)}</p>
    <p class="panel-label">Domain</p><p class="panel-value" style="color:${DOMAIN_COLORS[n.domain]||'#8892a4'}">${escapeHtml(n.domain||'—')}</p>
    ${projectsLine}
    ${userWordsHtml}
    ${rockySummaryHtml}
    ${pathfinderHtml}
    <p class="panel-label">Recall (R × M)</p>
    <p class="panel-value" style="color:${rColor}">${rPct}% <span style="font-size:10px;color:#555e7a">· R ${Math.round((n.retrievability||0)*100)}% · M ${Math.round((n.mastery||0)*100)}%</span></p>
    <div class="r-bar"><div class="r-fill" style="width:${rPct}%;background:${rColor}"></div></div>
    ${gracePill}
    <p class="panel-label">Reviews</p><p class="panel-value">${n.review_count||0}</p>
    ${lastUpdatedLine}
    ${revHTML}
    ${fbIcons}
    ${connHTML}
    ${bankHTML}
    <div class="lessons-section" id="lessons-section-${cssId(n.id)}" data-node-id="${escapeHtml(n.id)}"></div>
    <button class="panel-quiz-btn" data-action="quiz-node" data-node-id="${escapeHtml(n.id)}">Flashcard drill</button>
    <div style="display:flex;gap:6px;margin-top:6px">
      <button class="panel-quiz-btn" style="margin-top:0;flex:1;background:#1e2340;border:1px solid #303652" data-action="agent-quiz" data-topic="${escapeHtml(n.topic)}" title="Copy /rocky-quiz prompt for your coding agent">Quiz</button>
      <button class="panel-quiz-btn" style="margin-top:0;flex:1;background:#1a2e28;border:1px solid #1d9e75" data-action="agent-socratic" data-topic="${escapeHtml(n.topic)}" title="Copy /rocky-quiz --mode socratic prompt for Socratic walkthrough">Socratic</button>
      <button class="panel-quiz-btn" style="margin-top:0;flex:1;background:#2b233a;border:1px solid #8b6cd9" data-action="agent-feynman" data-topic="${escapeHtml(n.topic)}" title="Copy /rocky-quiz --mode feynman prompt — explain this topic without jargon">Feynman</button>
    </div>
    <button class="panel-discard-btn" data-id="${escapeHtml(n.id)}" data-topic="${escapeHtml(n.topic)}" onclick="panelDiscardClick(this)" title="Move this topic to the Recycle Bin">🗑 Discard topic</button>`;
  document.getElementById('detail-panel').classList.add('open');
  loadLessonsForTopic(n.id);
}

// Lessons section — captured study conversations attached to a topic.
// The paste-back surface at the top is the round-trip from the user's LLM
// chat back into Rocky: chat with ChatGPT/Claude/etc., copy the dialogue,
// paste here, server runs Whisper-style enrichment to refine the topic
// description and append new question-bank items.
//
// Re-rendered on each panel open. In-flight textarea state doesn't survive
// the close — that's a deliberate trade-off; users either save quickly or
// re-paste. Persisting unsent text would be more complex than it's worth.
async function loadLessonsForTopic(nodeId) {
  const root = document.getElementById('lessons-section-' + cssId(nodeId));
  if (!root) return;
  root.innerHTML = '';

  try {
    const resp = await fetch('/api/topic/lessons?node_id=' + encodeURIComponent(nodeId));
    if (!resp.ok) return;
    const json = await resp.json();
    const items = json.items || [];
    if (!items.length) return;

    root.innerHTML = `<p class="panel-label">Captured Lessons (${items.length})</p>${items.map(renderLessonRow).join('')}`;
  } catch (_) {}
}

function renderLessonRow(l) {
  const state = l.enrichment_error ? 'err' : (l.enriched_at ? 'ok' : 'pending');
  const agent = l.source_agent || 'unknown';
  const when = l.created_at ? relTime(l.created_at) : '';
  const summary = l.enrichment_error
    ? `<p class="lesson-summary err">${escapeHtml(l.enrichment_error)}</p>`
    : (l.enrichment_summary
        ? `<p class="lesson-summary">${escapeHtml(l.enrichment_summary)}${l.added_questions > 0 ? `<span class="lesson-added">+${l.added_questions} Q</span>` : ''}</p>`
        : `<p class="lesson-summary" style="color:#555e7a">Awaiting enrichment…</p>`);
  const msgs = Array.isArray(l.messages) ? l.messages : [];
  const msgsHTML = msgs.length
    ? msgs.map(m => `<span class="role">${escapeHtml(m.role || 'msg')}</span>${escapeHtml(m.content || '')}`).join('')
    : '<em>(empty)</em>';
  // Source-link line — when scraped from a chat the URL points to the
  // conversation tab; surfacing it lets the user reopen the dialogue.
  const safeUrl = safeHttpUrl(l.source_url);
  const linkLine = safeUrl
    ? `<a href="${escapeHtml(safeUrl)}" target="_blank" rel="noopener noreferrer" style="color:#7c9ef3;font-size:10px">source ↗</a>`
    : '';
  return `<div class="lesson-row" data-state="${state}">
    <div class="lesson-meta">
      <span><span class="lesson-agent">${escapeHtml(agent)}</span>${when ? ` · ${escapeHtml(when)}` : ''}</span>
      ${linkLine}
    </div>
    ${summary}
    <button class="lesson-toggle" data-action="lesson-toggle">show conversation</button>
    <div class="lesson-msgs">${msgsHTML}</div>
  </div>`;
}

function lessonToggle(btn) {
  const msgs = btn.nextElementSibling;
  if (!msgs) return;
  const open = msgs.classList.toggle('open');
  btn.textContent = open ? 'hide conversation' : 'show conversation';
}

// Delegated handler — keeps rows / buttons free of inline `onclick=` string interpolation.
document.addEventListener('click', (ev) => {
  const raw = ev.target;
  if (!(raw instanceof HTMLElement)) return;
  const t = raw.closest('[data-action]');
  if (!(t instanceof HTMLElement)) return;
  switch (t.dataset.action) {
    case 'lesson-toggle':  lessonToggle(t); break;
    case 'warp-node':      if (t.dataset.nodeId) warpFromPanel(t.dataset.nodeId); break;
    case 'quiz-node':      if (t.dataset.nodeId) startQuizNodes([t.dataset.nodeId]); break;
    case 'agent-quiz':     if (t.dataset.topic) copyAgentPrompt('quiz', [t.dataset.topic], t); break;
    case 'agent-socratic':  if (t.dataset.topic) copyAgentPrompt('socratic', [t.dataset.topic], t); break;
    case 'agent-feynman':  if (t.dataset.topic) copyAgentPrompt('feynman', [t.dataset.topic], t); break;
    case 'path-select': {
      activeDetailPathIdx = parseInt(t.dataset.pathIdx || '0', 10) || 0;
      const box = document.getElementById('pathfinder-box');
      if (box) box.innerHTML = buildPathfinderInner(activeDetailPathIdx);
      break;
    }
    case 'path-chart': loadActivePathToMapChart(); break;
    case 'path-flashcards': {
      const ch = activeDetailPaths[activeDetailPathIdx];
      if (ch && ch.length > 1) startQuizNodes(ch.slice(1).map(s => s.id));
      break;
    }
    case 'path-socratic': {
      const ch = activeDetailPaths[activeDetailPathIdx];
      if (ch && ch.length > 1) copyAgentPrompt('socratic', ch.slice(1).map(s => s.topic), t);
      break;
    }
    case 'path-feynman': {
      const ch = activeDetailPaths[activeDetailPathIdx];
      if (ch && ch.length > 1) copyAgentPrompt('feynman', ch.slice(1).map(s => s.topic), t);
      break;
    }
  }
});

// Sanitise a node id for use as part of an element id (UUIDs are safe; this
// is defensive against any future change to id format).
function cssId(s) { return String(s).replace(/[^A-Za-z0-9_-]/g, '_'); }

// Reusable feedback widget. Two icons, each opens an inline textarea on
// click; submitting appends `## kind\n<text>\n` to FEEDBACK.md. No date —
// timestamps live in git history if anyone needs them.
function renderFeedbackWidget() {
  return `
    <div class="feedback-row">
      <span class="feedback-row-label">Feedback:</span>
      <button class="topic-fb-btn" title="Bug — something is wrong" onclick="toggleFeedbackForm(this, 'bug')">🐛</button>
      <button class="topic-fb-btn" title="Suggest an improvement" onclick="toggleFeedbackForm(this, 'idea')">💡</button>
    </div>`;
}

function toggleFeedbackForm(btn, kind) {
  const row = btn.closest('.feedback-row');
  if (!row) return;
  const existing = row.querySelector('.feedback-form');
  if (existing) {
    if (existing.dataset.kind === kind) { existing.remove(); return; }
    existing.remove();
  }
  const form = document.createElement('div');
  form.className = 'feedback-form';
  form.dataset.kind = kind;
  const label = kind === 'bug' ? '🐛 bug' : '💡 idea';
  form.innerHTML = `
    <textarea placeholder="What's the ${kind}? Short note is fine."></textarea>
    <div class="feedback-form-actions">
      <button class="feedback-cancel">Cancel</button>
      <button class="feedback-submit">Send</button>
    </div>`;
  row.appendChild(form);
  const ta = form.querySelector('textarea');
  ta.focus();
  form.querySelector('.feedback-cancel').onclick = () => form.remove();
  form.querySelector('.feedback-submit').onclick = async () => {
    const text = ta.value.trim();
    if (!text) { ta.focus(); return; }
    const submit = form.querySelector('.feedback-submit');
    submit.disabled = true; submit.textContent = 'Sending…';
    try {
      const r = await fetch('/api/feedback/append', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ text: `\n\n## ${label}\n${text}\n` }),
      });
      if (r.ok) {
        form.innerHTML = '<div class="feedback-ok">Logged ✓ — open Feedback to edit</div>';
        setTimeout(() => form.remove(), 2400);
      } else {
        submit.disabled = false; submit.textContent = 'Send';
        ta.classList.add('error');
      }
    } catch (_) {
      submit.disabled = false; submit.textContent = 'Send';
    }
  };
  // Esc cancels.
  ta.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') form.remove();
    if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) form.querySelector('.feedback-submit').click();
  });
}

function openTaxPanel(n) {
  document.getElementById('taxonomy-panel').classList.add('open');
  const items = DATA.nodes.filter(t=>t.domain===n.topic&&t.kind!=='domain').sort((a,b)=>a.topic.localeCompare(b.topic));
  document.getElementById('tax-list').innerHTML = items.map(t=>`
    <li onclick="selectGraphNode('${t.id}')" style="border-left:2px solid ${CLASS_COLORS[t.classification]||'#607d8b'}">
      ${t.topic}
      <span class="badge">${Math.round((t.recall_now||0)*100)}%</span>
    </li>`).join('');
}

function closeDetailPanel() {
  document.getElementById('detail-panel').classList.remove('open');
  selectedNode = null;
  // Drop the anchored 1-hop expansion so off-screen neighbours can be culled.
  if (typeof reconcileLiveNodes === 'function' && mapInitialised) reconcileLiveNodes();
}
function closeTaxPanel() { document.getElementById('taxonomy-panel').classList.remove('open'); }

// ── Feedback view ──────────────────────────────────────────
const FEEDBACK_EMAIL = 'rocky@nabeelvandayar.com';

async function loadFeedback() {
  const ta = document.getElementById('feedback-textarea');
  const status = document.getElementById('feedback-status');
  status.textContent = '';
  status.className = 'fb-status';
  try {
    const r = await fetch('/api/feedback');
    if (!r.ok) throw new Error('read failed');
    ta.value = await r.text();
  } catch (e) {
    status.classList.add('error');
    status.textContent = 'Could not load — try again.';
  }
}

async function feedbackSave() {
  const ta = document.getElementById('feedback-textarea');
  const status = document.getElementById('feedback-status');
  status.className = 'fb-status';
  status.textContent = 'Saving…';
  try {
    const r = await fetch('/api/feedback', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ content: ta.value })
    });
    if (!r.ok) throw new Error('save failed');
    status.classList.add('success');
    status.textContent = 'Saved to ~/.rocky/FEEDBACK.md';
    setTimeout(() => { status.textContent = ''; status.className = 'fb-status'; }, 2400);
  } catch (e) {
    status.classList.add('error');
    status.textContent = 'Save failed.';
  }
}

// Copy just the email address (for the call-to-action link) — small win
// over making the user select-and-copy the inline code element.
async function feedbackCopyEmail(btn) {
  const original = btn.textContent;
  try {
    await navigator.clipboard.writeText(FEEDBACK_EMAIL);
    btn.textContent = 'copied ✓';
    btn.disabled = true;
    setTimeout(() => { btn.textContent = original; btn.disabled = false; }, 1800);
  } catch (_) {
    btn.textContent = 'copy failed';
    setTimeout(() => { btn.textContent = original; }, 1800);
  }
}

async function feedbackCopy() {
  const ta = document.getElementById('feedback-textarea');
  const status = document.getElementById('feedback-status');
  status.className = 'fb-status';
  try {
    await navigator.clipboard.writeText(ta.value);
    status.classList.add('success');
    status.textContent = 'Copied to clipboard';
    setTimeout(() => { status.textContent = ''; status.className = 'fb-status'; }, 2000);
  } catch (e) {
    // Fallback: select the textarea + execCommand
    ta.select();
    try { document.execCommand('copy'); ta.setSelectionRange(0, 0);
      status.classList.add('success'); status.textContent = 'Copied to clipboard';
    } catch {
      status.classList.add('error'); status.textContent = 'Copy failed.';
    }
  }
}

async function feedbackShare() {
  const ta = document.getElementById('feedback-textarea');
  const status = document.getElementById('feedback-status');
  const content = ta.value;
  status.className = 'fb-status';
  if (!content.trim()) {
    status.classList.add('error');
    status.textContent = 'Nothing to share — write some feedback first.';
    return;
  }
  // mailto: limit varies (~2KB on most clients). If we exceed it, fall back to copy.
  const subject = 'Rocky feedback';
  const body = content;
  const mailto = `mailto:${FEEDBACK_EMAIL}?subject=${encodeURIComponent(subject)}&body=${encodeURIComponent(body)}`;
  if (mailto.length < 2000) {
    window.location.href = mailto;
    status.classList.add('success');
    status.textContent = `Opening your mail client to ${FEEDBACK_EMAIL}…`;
    return;
  }
  // Too long for mailto — copy and tell the user.
  try {
    await navigator.clipboard.writeText(content);
    window.location.href = `mailto:${FEEDBACK_EMAIL}?subject=${encodeURIComponent(subject)}&body=Pasted%20from%20clipboard%20%E2%80%94%20see%20FEEDBACK.md%20contents%20below.`;
    status.classList.add('success');
    status.textContent = `Too long for mailto — copied to clipboard. Paste into the email body.`;
  } catch (e) {
    status.classList.add('error');
    status.textContent = `Could not copy automatically. Use the Copy button, then email ${FEEDBACK_EMAIL}.`;
  }
}

async function feedbackMicStart(ev) {
  const btn = document.getElementById('feedback-mic-btn');
  const hint = document.getElementById('feedback-mic-hint');
  await startMic(ev, {
    btn, hint,
    onTranscript: (transcript) => {
      const t = (transcript || '').trim();
      if (!t) return;
      const ta = document.getElementById('feedback-textarea');
      ta.value = (ta.value && !ta.value.endsWith('\n') ? ta.value + '\n\n' : ta.value) + t;
      ta.scrollTop = ta.scrollHeight;
    }
  });
}

async function feedbackMicStop(ev) {
  await stopMic(ev);
}

let bankDeleteCtx = null;

function bankDeleteOpen(ev, btn) {
  ev.stopPropagation();
  bankDeleteCtx = {
    nodeId: btn.dataset.nodeId,
    qIdx: parseInt(btn.dataset.qIdx, 10),
  };
  const overlay = document.getElementById('bank-delete-overlay');
  overlay.querySelectorAll('input[name="bd-reason"]').forEach(r => { r.checked = r.value === 'not relevant'; });
  document.getElementById('bd-other-text').value = '';
  document.getElementById('bd-other-text').classList.remove('visible');
  overlay.classList.add('visible');
  // Wire up the radio change handler (idempotent)
  overlay.querySelectorAll('input[name="bd-reason"]').forEach(r => {
    r.onchange = () => {
      const ta = document.getElementById('bd-other-text');
      if (r.value === 'other' && r.checked) {
        ta.classList.add('visible');
        ta.focus();
      } else if (r.checked) {
        ta.classList.remove('visible');
      }
    };
  });
}

function bankDeleteClose() {
  document.getElementById('bank-delete-overlay').classList.remove('visible');
  bankDeleteCtx = null;
}

async function bankDeleteConfirm() {
  if (!bankDeleteCtx) return;
  const ctx = bankDeleteCtx;
  const sel = document.querySelector('input[name="bd-reason"]:checked');
  let reason = sel ? sel.value : '';
  if (reason === 'other') {
    reason = document.getElementById('bd-other-text').value.trim();
    if (!reason) { document.getElementById('bd-other-text').focus(); return; }
  }
  const btn = document.getElementById('bd-confirm-btn');
  btn.disabled = true; btn.textContent = 'Removing…';
  try {
    const r = await fetch('/api/topic/delete-question', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ node_id: ctx.nodeId, q_idx: ctx.qIdx, reason })
    });
    if (!r.ok) throw new Error('delete failed');
    bankDeleteClose();
    btn.disabled = false; btn.textContent = 'Remove';
    await refreshData();
    const updated = (DATA?.nodes || []).find(x => x.id === ctx.nodeId);
    if (updated && document.getElementById('detail-panel').classList.contains('open')) {
      openDetailPanel(updated);
    }
  } catch (e) {
    btn.disabled = false;
    btn.textContent = 'Try again';
  }
}

async function bankMicStart(ev, btn) {
  ev.stopPropagation();
  const card = btn.closest('.bank-flip');
  let hint = card.querySelector('.bank-mic-hint');
  if (!hint) {
    hint = document.createElement('div');
    hint.className = 'bank-mic-hint';
    card.querySelector('.bank-q').appendChild(hint);
  }
  await startMic(ev, { btn, hint });
}

async function bankMicStop(ev, btn) {
  ev.stopPropagation();
  const card = btn.closest('.bank-flip');
  const nodeId = btn.dataset.nodeId;
  const qIdx = parseInt(btn.dataset.qIdx, 10);
  const node = (DATA?.nodes || []).find(n => n.id === nodeId);
  const q = node?.question_bank?.[qIdx];
  if (!q) { await stopMic(ev); return; }

  // Spoken self-check (ADR 0010): transcribe locally via whisper.cpp, flip the
  // card, and show the user's spoken words next to the ideal answer so they can
  // honestly self-score with ✗ / ~ / ✓ / ★ (zero LLM required).
  if (micState.opts && micState.opts.btn === btn) {
    micState.opts.onTranscript = async (transcript) => {
      const t = (transcript || '').trim();
      const hint = card.querySelector('.bank-mic-hint');
      if (!t) {
        if (hint) { hint.classList.add('error'); hint.textContent = 'Nothing heard — hold the button while speaking.'; }
        return;
      }
      card.dataset.spokenAnswer = t;
      card.classList.add('flipped');
      const evalBox = card.querySelector('.bank-eval');
      evalBox.style.display = 'block';
      evalBox.innerHTML = `<div class="bank-eval-score" style="color:#1d9e75">Your spoken answer (saved on score)</div>
        <div>${escapeHtml(t)}</div>`;
    };
  }
  await stopMic(ev);
}

async function bankScore(ev, btn) {
  ev.stopPropagation();
  const score = parseFloat(btn.dataset.score);
  const nodeId = btn.dataset.nodeId;
  const qIdx = parseInt(btn.dataset.qIdx, 10);
  const card = btn.closest('.bank-flip');
  const node = (DATA?.nodes || []).find(n => n.id === nodeId);
  const q = node?.question_bank?.[qIdx];
  if (!q) return;
  const buttons = card.querySelectorAll('.bank-score-btn');
  buttons.forEach(b => b.disabled = true);
  btn.classList.add('selected');
  const fb = card.querySelector('.bank-score-feedback');
  try {
    const resp = await fetch('/api/quiz/assess', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        node_id: nodeId,
        score,
        question: q.question,
        answer: card.dataset.spokenAnswer || '',
      })
    });
    if (!resp.ok) throw new Error('assess failed');
    // Rocky-quote sign-off mirrors the end-of-quiz style — a one-liner under
    // the recorded label, in Rocky's voice when personality is on.
    const quote = pickRockyQuoteForScore(score);
    const quoteHtml = quote ? `<div class="rocky-quote" style="margin-top:6px">${escapeHtml(quote)}</div>` : '';
    fb.innerHTML = `<div>Recorded · ${scoreLabel(score)}</div>${quoteHtml}`;
    fb.classList.add('visible');
    setTimeout(() => {
      card.classList.add('scored');
      card.classList.remove('flipped');
    }, 700);
    setTimeout(async () => {
      await refreshData();
      // Re-render the detail panel with updated recall/review stats
      const updated = (DATA?.nodes || []).find(x => x.id === nodeId);
      if (updated && document.getElementById('detail-panel').classList.contains('open')) {
        openDetailPanel(updated);
      }
    }, 1200);
  } catch (e) {
    buttons.forEach(b => b.disabled = false);
    btn.classList.remove('selected');
    fb.textContent = 'Failed to record — try again';
    fb.style.color = '#e74c3c';
    fb.classList.add('visible');
  }
}

function scoreLabel(s) {
  if (s>=.9) return '★ Mastered';
  if (s>=.7) return '✓ Known';
  if (s>=.4) return '~ Partly';
  return '✗ Gap';
}

// "Teach me this" — Copy & Go mechanic for the question bank.
// Clicking an LLM button copies a prompt template (configured under [teach]
// in ~/.config/rocky/config.toml) to the clipboard with the question/answer
// interpolated, then opens the chosen LLM in a new tab so the user can paste
// straight in. Same flow as NOTES/lab/llm-export-tester.html, scoped to a
// single bank flashcard. Targets are configurable — [teach].targets is a
// subset of: chatgpt, claude, gemini, perplexity, copilot, deepseek.
//
// Mode toggle (Student vs Teacher) picks which prompt template fires:
//   Student → "Teach me about {topic}…"  (LLM teaches user)
//   Teacher → "Let me teach you {topic}…" (user explains, LLM critiques)
// Both templates are independently configurable via [teach].student_prompt
// and [teach].teacher_prompt in the TOML. The selected mode persists in
// localStorage so it carries across page reloads.
const DEFAULT_STUDENT_PROMPT =
  'I\'m reviewing the topic "{topic}" from my Rocky knowledge graph and ' +
  'want a deeper explanation.\n\n' +
  'Question: {question}\n' +
  'Canonical answer: {answer}\n\n' +
  'Please teach me this topic step-by-step — explain why the answer is what ' +
  'it is, walk through the underlying concepts, and add concrete examples ' +
  'or edge cases I might be missing.';
const DEFAULT_TEACHER_PROMPT =
  'Let me teach you about "{topic}" — pretend you\'re a student trying to ' +
  'learn this concept. I\'m going to explain it in my own words to test my ' +
  'understanding (Feynman technique).\n\n' +
  'Reference Q&A from my knowledge graph:\n' +
  'Q: {question}\n' +
  'A: {answer}\n\n' +
  'After I explain (in my next message), please:\n' +
  '1. Tell me what I got right.\n' +
  '2. Point out any inaccuracies, missing nuance, or weak analogies.\n' +
  '3. Ask one follow-up question that probes the part I explained least clearly.';
const DEFAULT_TEACH_TARGETS = ['chatgpt', 'claude', 'gemini', 'perplexity', 'copilot', 'deepseek'];

let teachMode = (localStorage.getItem('teachMode') === 'teacher') ? 'teacher' : 'student';

function teachModeTip() {
  return teachMode === 'teacher'
    ? 'Feynman mode — you explain the topic, the LLM critiques. Click to switch to Socratic.'
    : 'Socratic mode — the LLM guides you step-by-step. Click to switch to Feynman.';
}

function toggleTeachMode(ev) {
  // Stop the click bubbling to the card's flip handler.
  if (ev) ev.stopPropagation();
  teachMode = teachMode === 'teacher' ? 'student' : 'teacher';
  try { localStorage.setItem('teachMode', teachMode); } catch (_) {}
  // Sync every visible mode-toggle without re-rendering the panel (keeps
  // any in-flight mic/eval state intact). CSS data-mode selector handles
  // the colour + knob slide animation.
  const tip = teachModeTip();
  document.querySelectorAll('.bank-mode-toggle').forEach(el => {
    el.dataset.mode = teachMode;
    el.setAttribute('title', tip);
    el.setAttribute('aria-checked', teachMode === 'teacher' ? 'true' : 'false');
  });
}

// Each agent: id, display name, landing URL (the Copy & Go destination), and
// the brand mark as inline SVG. Marks are sourced from Simple Icons
// (https://simpleicons.org), which distributes brand SVG path data under
// CC0. Microsoft Copilot doesn't have a Simple Icons slug; GitHub Copilot's
// mark is used as the closest licensed Copilot-family equivalent. Each path
// uses currentColor so CSS controls the brand tint.
const TEACH_AGENTS = {
  chatgpt: {
    name: 'ChatGPT',
    url: 'https://chatgpt.com/',
    svg: '<svg viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M22.2819 9.8211a5.9847 5.9847 0 0 0-.5157-4.9108 6.0462 6.0462 0 0 0-6.5098-2.9A6.0651 6.0651 0 0 0 4.9807 4.1818a5.9847 5.9847 0 0 0-3.9977 2.9 6.0462 6.0462 0 0 0 .7427 7.0966 5.98 5.98 0 0 0 .511 4.9107 6.051 6.051 0 0 0 6.5146 2.9001A5.9847 5.9847 0 0 0 13.2599 24a6.0557 6.0557 0 0 0 5.7718-4.2058 5.9894 5.9894 0 0 0 3.9977-2.9001 6.0557 6.0557 0 0 0-.7475-7.0729zm-9.022 12.6081a4.4755 4.4755 0 0 1-2.8764-1.0408l.1419-.0804 4.7783-2.7582a.7948.7948 0 0 0 .3927-.6813v-6.7369l2.02 1.1686a.071.071 0 0 1 .038.052v5.5826a4.504 4.504 0 0 1-4.4945 4.4944zm-9.6607-4.1254a4.4708 4.4708 0 0 1-.5346-3.0137l.142.0852 4.783 2.7582a.7712.7712 0 0 0 .7806 0l5.8428-3.3685v2.3324a.0804.0804 0 0 1-.0332.0615L9.74 19.9502a4.4992 4.4992 0 0 1-6.1408-1.6464zM2.3408 7.8956a4.485 4.485 0 0 1 2.3655-1.9728V11.6a.7664.7664 0 0 0 .3879.6765l5.8144 3.3543-2.0201 1.1685a.0757.0757 0 0 1-.071 0l-4.8303-2.7865A4.504 4.504 0 0 1 2.3408 7.872zm16.5963 3.8558L13.1038 8.364 15.1192 7.2a.0757.0757 0 0 1 .071 0l4.8303 2.7913a4.4944 4.4944 0 0 1-.6765 8.1042v-5.6772a.79.79 0 0 0-.407-.667zm2.0107-3.0231l-.142-.0852-4.7735-2.7818a.7759.7759 0 0 0-.7854 0L9.409 9.2297V6.8974a.0662.0662 0 0 1 .0284-.0615l4.8303-2.7866a4.4992 4.4992 0 0 1 6.6802 4.66zM8.3065 12.863l-2.02-1.1638a.0804.0804 0 0 1-.038-.0567V6.0742a4.4992 4.4992 0 0 1 7.3757-3.4537l-.142.0805L8.704 5.459a.7948.7948 0 0 0-.3927.6813zm1.0976-2.3654l2.602-1.4998 2.6069 1.4998v2.9994l-2.5974 1.4997-2.6067-1.4997Z"/></svg>',
  },
  claude: {
    name: 'Claude',
    url: 'https://claude.ai/new',
    svg: '<svg viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="m4.7144 15.9555 4.7174-2.6471.079-.2307-.079-.1275h-.2307l-.7893-.0486-2.6956-.0729-2.3375-.0971-2.2646-.1214-.5707-.1215-.5343-.7042.0546-.3522.4797-.3218.686.0608 1.5179.1032 2.2767.1578 1.6514.0972 2.4468.255h.3886l.0546-.1579-.1336-.0971-.1032-.0972L6.973 9.8356l-2.55-1.6879-1.3356-.9714-.7225-.4918-.3643-.4614-.1578-1.0078.6557-.7225.8803.0607.2246.0607.8925.686 1.9064 1.4754 2.4893 1.8336.3643.3035.1457-.1032.0182-.0728-.164-.2733-1.3539-2.4467-1.445-2.4893-.6435-1.032-.17-.6194c-.0607-.255-.1032-.4674-.1032-.7285L6.287.1335 6.6997 0l.9957.1336.419.3642.6192 1.4147 1.0018 2.2282 1.5543 3.0296.4553.8985.2429.8318.091.255h.1579v-.1457l.1275-1.706.2368-2.0947.2307-2.6957.0789-.7589.3764-.9107.7468-.4918.5828.2793.4797.686-.0668.4433-.2853 1.8517-.5586 2.9021-.3643 1.9429h.2125l.2429-.2429.9835-1.3053 1.6514-2.0643.7286-.8196.85-.9046.5464-.4311h1.0321l.759 1.1293-.34 1.1657-1.0625 1.3478-.8804 1.1414-1.2628 1.7-.7893 1.36.0729.1093.1882-.0183 2.8535-.607 1.5421-.2794 1.8396-.3157.8318.3886.091.3946-.3278.8075-1.967.4857-2.3072.4614-3.4364.8136-.0425.0304.0486.0607 1.5482.1457.6618.0364h1.621l3.0175.2247.7892.522.4736.6376-.079.4857-1.2142.6193-1.6393-.3886-3.825-.9107-1.3113-.3279h-.1822v.1093l1.0929 1.0686 2.0035 1.8092 2.5075 2.3314.1275.5768-.3218.4554-.34-.0486-2.2039-1.6575-.85-.7468-1.9246-1.621h-.1275v.17l.4432.6496 2.3436 3.5214.1214 1.0807-.17.3521-.6071.2125-.6679-.1214-1.3721-1.9246L14.38 17.959l-1.1414-1.9428-.1397.079-.674 7.2552-.3156.3703-.7286.2793-.6071-.4614-.3218-.7468.3218-1.4753.3886-1.9246.3157-1.53.2853-1.9004.17-.6314-.0121-.0425-.1397.0182-1.4328 1.9672-2.1796 2.9446-1.7243 1.8456-.4128.164-.7164-.3704.0667-.6618.4008-.5889 2.386-3.0357 1.4389-1.882.929-1.0868-.0062-.1579h-.0546l-6.3385 4.1164-1.1293.1457-.4857-.4554.0608-.7467.2307-.2429 1.9064-1.3114Z"/></svg>',
  },
  gemini: {
    name: 'Gemini',
    url: 'https://gemini.google.com/app',
    svg: '<svg viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M11.04 19.32Q12 21.51 12 24q0-2.49.93-4.68.96-2.19 2.58-3.81t3.81-2.55Q21.51 12 24 12q-2.49 0-4.68-.93a12.3 12.3 0 0 1-3.81-2.58 12.3 12.3 0 0 1-2.58-3.81Q12 2.49 12 0q0 2.49-.96 4.68-.93 2.19-2.55 3.81a12.3 12.3 0 0 1-3.81 2.58Q2.49 12 0 12q2.49 0 4.68.96 2.19.93 3.81 2.55t2.55 3.81"/></svg>',
  },
  perplexity: {
    name: 'Perplexity',
    url: 'https://www.perplexity.ai/',
    svg: '<svg viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M22.3977 7.0896h-2.3106V.0676l-7.5094 6.3542V.1577h-1.1554v6.1966L4.4904 0v7.0896H1.6023v10.3976h2.8882V24l6.932-6.3591v6.2005h1.1554v-6.0469l6.9318 6.1807v-6.4879h2.8882V7.0896zm-3.4657-4.531v4.531h-5.355l5.355-4.531zm-13.2862.0676 4.8691 4.4634H5.6458V2.6262zM2.7576 16.332V8.245h7.8476l-6.1149 6.1147v1.9723H2.7576zm2.8882 5.0404v-3.8852h.0001v-2.6488l5.7763-5.7764v7.0111l-5.7764 5.2993zm12.7086.0248-5.7766-5.1509V9.0618l5.7766 5.7766v6.5588zm2.8882-5.0652h-1.733v-1.9723L13.3948 8.245h7.8478v8.087z"/></svg>',
  },
  copilot: {
    name: 'Copilot',
    url: 'https://copilot.microsoft.com/',
    svg: '<svg viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M23.922 16.997C23.061 18.492 18.063 22.02 12 22.02 5.937 22.02.939 18.492.078 16.997A.641.641 0 0 1 0 16.741v-2.869a.883.883 0 0 1 .053-.22c.372-.935 1.347-2.292 2.605-2.656.167-.429.414-1.055.644-1.517a10.098 10.098 0 0 1-.052-1.086c0-1.331.282-2.499 1.132-3.368.397-.406.89-.717 1.474-.952C7.255 2.937 9.248 1.98 11.978 1.98c2.731 0 4.767.957 6.166 2.093.584.235 1.077.546 1.474.952.85.869 1.132 2.037 1.132 3.368 0 .368-.014.733-.052 1.086.23.462.477 1.088.644 1.517 1.258.364 2.233 1.721 2.605 2.656a.841.841 0 0 1 .053.22v2.869a.641.641 0 0 1-.078.256Zm-11.75-5.992h-.344a4.359 4.359 0 0 1-.355.508c-.77.947-1.918 1.492-3.508 1.492-1.725 0-2.989-.359-3.782-1.259a2.137 2.137 0 0 1-.085-.104L4 11.746v6.585c1.435.779 4.514 2.179 8 2.179 3.486 0 6.565-1.4 8-2.179v-6.585l-.098-.104s-.033.045-.085.104c-.793.9-2.057 1.259-3.782 1.259-1.59 0-2.738-.545-3.508-1.492a4.359 4.359 0 0 1-.355-.508Zm2.328 3.25c.549 0 1 .451 1 1v2c0 .549-.451 1-1 1-.549 0-1-.451-1-1v-2c0-.549.451-1 1-1Zm-5 0c.549 0 1 .451 1 1v2c0 .549-.451 1-1 1-.549 0-1-.451-1-1v-2c0-.549.451-1 1-1Zm3.313-6.185c.136 1.057.403 1.913.878 2.497.442.544 1.134.938 2.344.938 1.573 0 2.292-.337 2.657-.751.384-.435.558-1.15.558-2.361 0-1.14-.243-1.847-.705-2.319-.477-.488-1.319-.862-2.824-1.025-1.487-.161-2.192.138-2.533.529-.269.307-.437.808-.438 1.578v.021c0 .265.021.562.063.893Zm-1.626 0c.042-.331.063-.628.063-.894v-.02c0-.77-.169-1.272-.438-1.578-.341-.391-1.046-.69-2.533-.529-1.505.163-2.347.537-2.824 1.025-.462.472-.705 1.179-.705 2.319 0 1.211.175 1.926.558 2.361.365.414 1.084.751 2.657.751 1.21 0 1.902-.394 2.344-.938.475-.584.742-1.44.878-2.497Z"/></svg>',
  },
  deepseek: {
    name: 'DeepSeek',
    url: 'https://chat.deepseek.com/',
    svg: '<svg viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg"><path d="M23.748 4.482c-.254-.124-.364.113-.512.234-.051.039-.094.09-.137.136-.372.397-.806.657-1.373.626-.829-.046-1.537.214-2.163.848-.133-.782-.575-1.248-1.247-1.548-.352-.155-.708-.311-.955-.65-.172-.241-.219-.51-.305-.774-.055-.16-.11-.323-.293-.35-.2-.031-.278.136-.356.276-.313.572-.434 1.202-.422 1.84.027 1.436.633 2.58 1.838 3.393.137.094.172.187.129.323-.082.28-.18.552-.266.833-.055.179-.137.218-.329.14a5.526 5.526 0 0 1-1.736-1.18c-.857-.828-1.631-1.742-2.597-2.458a11.365 11.365 0 0 0-.689-.471c-.985-.957.13-1.743.388-1.836.27-.098.094-.432-.778-.428-.872.004-1.67.295-2.687.684a3.055 3.055 0 0 1-.465.137 9.597 9.597 0 0 0-2.883-.102c-1.885.21-3.39 1.102-4.497 2.623C.082 8.606-.231 10.684.152 12.85c.403 2.284 1.569 4.175 3.36 5.653 1.858 1.533 3.997 2.284 6.438 2.14 1.482-.085 3.133-.284 4.994-1.86.47.234.962.327 1.78.397.63.059 1.236-.03 1.705-.128.735-.156.684-.837.419-.961-2.155-.998-1.682-.59-2.113-.92 1.096-1.296 2.768-3.6 3.284-6.733.04-.247.007-.404 0-.61-.004-.124.027-.173.171-.188a4.654 4.654 0 0 0 1.624-.512c1.471-.778 2.065-2.058 2.206-3.43.022-.207-.002-.422-.272-.516ZM11.581 18c-2.089-1.642-3.102-2.183-3.52-2.16-.392.024-.321.471-.235.763.09.288.207.486.371.74.114.16.192.398-.10.61-.398.246-1.005.066-1.05.034-1.219-.682-2.232-1.59-2.945-2.79-.737-1.243-1.165-2.578-1.236-3.97-.018-.336.082-.473.408-.532a4.21 4.21 0 0 1 1.31-.012c1.86.295 3.443 1.13 4.77 2.46.755.756 1.327 1.66 1.918 2.53.628.92 1.305 1.797 2.17 2.519.305.255.55.45.781.589-.7.07-1.868.083-2.667-.531zm.872-5.62a.318.318 0 0 1 .322-.32.32.32 0 0 1 .238.107.317.317 0 0 1 .083.221.318.318 0 1 1-.643-.008zm3.222 1.654c-.207.084-.414.156-.612.164a1.272 1.272 0 0 1-.811-.247c-.276-.219-.475-.34-.559-.717a1.404 1.404 0 0 1 .014-.616c.072-.346-.008-.567-.252-.768-.198-.163-.451-.207-.728-.207a.78.78 0 0 1-.357-.108c-.115-.07-.211-.165-.144-.346.022-.058.166-.202.201-.226.398-.224.857-.151 1.281.018.393.158.69.452 1.117.864.437.43.515.55.764.94.196.305.375.618.497.977.075.221-.029.404-.246.498z"/></svg>',
  },
};

function teachTargets() {
  const arr = (DATA?.teach?.targets);
  if (Array.isArray(arr)) return arr.filter(id => TEACH_AGENTS[id]);
  return DEFAULT_TEACH_TARGETS;
}

function renderTeachRow(nodeId, qIdx) {
  const targets = teachTargets();
  if (!targets.length) return '';
  const buttons = targets.map(id => {
    const a = TEACH_AGENTS[id];
    return `<button class="bank-teach-btn" data-agent="${id}" data-node-id="${escapeHtml(nodeId)}" data-q-idx="${qIdx}"
        aria-label="${a.name}"
        title="${a.name} — copy prompt and open"
        onclick="bankTeachCopyGo(event, this)">${a.svg}</button>`;
  }).join('');
  const toggle = `<button class="bank-mode-toggle" type="button" role="switch"
      data-mode="${teachMode}" aria-checked="${teachMode==='teacher'?'true':'false'}"
      onclick="toggleTeachMode(event)" title="${teachModeTip()}">
      <span class="bank-mode-knob">
        <svg class="bank-mode-svg bank-mode-svg-student" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M4 19.5A2.5 2.5 0 0 1 6.5 17H20"/>
          <path d="M6.5 2H20v20H6.5A2.5 2.5 0 0 1 4 19.5v-15A2.5 2.5 0 0 1 6.5 2z"/>
        </svg>
        <svg class="bank-mode-svg bank-mode-svg-teacher" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M22 10 12 5 2 10l10 5 10-5z"/>
          <path d="M6 12v5c0 0 3 3 6 3s6-3 6-3v-5"/>
          <line x1="22" y1="10" x2="22" y2="16"/>
        </svg>
      </span>
    </button>`;
  return `<div class="bank-teach-row">${toggle}${buttons}</div>`;
}

function buildTeachPrompt(topic, q) {
  const t = DATA?.teach || {};
  const tpl = teachMode === 'teacher'
    ? (t.teacher_prompt || DEFAULT_TEACHER_PROMPT)
    : (t.student_prompt || DEFAULT_STUDENT_PROMPT);
  const subs = {
    '{topic}': topic.topic || '',
    '{question}': q.question || '',
    '{answer}': q.answer || '',
    '{clue}': q.clue || '',
    '{domain}': topic.domain || '',
  };
  return tpl.replace(/\{topic\}|\{question\}|\{answer\}|\{clue\}|\{domain\}/g, m => subs[m] ?? '');
}

async function bankTeachCopyGo(ev, btn) {
  ev.stopPropagation();
  const agent = TEACH_AGENTS[btn.dataset.agent];
  if (!agent) return;
  const nodeId = btn.dataset.nodeId;
  const qIdx = parseInt(btn.dataset.qIdx, 10);
  const node = (DATA?.nodes || []).find(n => n.id === nodeId);
  const q = node?.question_bank?.[qIdx];
  if (!node || !q) return;
  const text = buildTeachPrompt(node, q);
  let copied = false;
  try {
    await navigator.clipboard.writeText(text);
    copied = true;
  } catch (_) {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    try { copied = document.execCommand('copy'); } catch {}
    document.body.removeChild(ta);
  }
  const originalTitle = btn.getAttribute('title');
  if (copied) {
    btn.classList.add('copied');
    btn.setAttribute('title', `Copied · opening ${agent.name}…`);
    // Brief delay so the user sees the green flash before the new tab steals
    // focus. After the chat, the user comes back here and pastes the
    // conversation into the topic card's "Capture a study chat" surface to
    // close the loop — see loadLessonsForTopic for that UI.
    setTimeout(() => window.open(agent.url, '_blank', 'noopener'), 350);
  } else {
    btn.classList.add('copy-failed');
    btn.setAttribute('title', 'Copy failed');
  }
  setTimeout(() => {
    btn.classList.remove('copied', 'copy-failed');
    if (originalTitle != null) btn.setAttribute('title', originalTitle);
  }, 1600);
}

// ══════════════════════════════════════════════════════════
// QUIZ
// ══════════════════════════════════════════════════════════
let quizState = null;

async function quizProject(repo) {
  // Get stale/gap nodes for this project, sorted by retrievability asc
  const nodes = DATA.nodes.filter(n=>n.repo===repo&&n.kind!=='domain'&&n.kind!=='user')
    .sort((a,b)=>(a.recall_now||0)-(b.recall_now||0))
    .slice(0,20);
  if (nodes.length===0) { alert('No topics found for '+repo); return; }
  await startQuizNodes(nodes.map(n=>n.id));
}

async function quizSelected() {
  const ids = [...selectedSet].filter(id=>DATA.nodes.find(n=>n.id===id&&n.kind!=='domain'&&n.kind!=='user'));
  if (ids.length===0) { alert('Select topics first (Shift+click)'); return; }
  await startQuizNodes(ids);
}

async function startQuizNodes(nodeIds) {
  const resp = await fetch('/api/quiz/start', {
    method:'POST', headers:{'Content-Type':'application/json'},
    body: JSON.stringify({node_ids: nodeIds})
  });
  if (!resp.ok) { console.error('quiz/start failed'); return; }
  const data = await resp.json();
  if (data.questions.length===0) { alert('No questions available'); return; }
  quizState = {
    questions: data.questions,
    llmAvailable: data.llm_available,
    current: 0,
    useLLM: false,
    scores: [],
    totalScore: 0
  };
  showQuizQuestion();
  document.getElementById('quiz-overlay').classList.add('visible');
}

function showQuizQuestion() {
  const {questions, current, llmAvailable} = quizState;
  const q = questions[current];
  const total = questions.length;
  const pct = (current/total*100)+'%';

  document.getElementById('qm-progress').style.width = pct;
  // Nav arrows are visible only when there's something to navigate (>1 q).
  // Prev disabled at index 0; next acts as skip on the last index → summary.
  const navHTML = total > 1
    ? `<button class="qm-nav-btn" id="qm-prev" onclick="quizNavPrev()" title="Previous question" ${current === 0 ? 'disabled' : ''}>←</button>
       <button class="qm-nav-btn" id="qm-next-nav" onclick="quizNavNext()" title="${current === total - 1 ? 'Finish' : 'Skip to next question'}">→</button>`
    : '';
  document.getElementById('qm-meta').innerHTML =
    `<span>${escapeHtml(q.domain||'Topic')}</span><span>${current+1} / ${total}</span>` + navHTML;
  document.getElementById('qm-question').textContent = q.question;
  document.getElementById('qm-clue').textContent = q.clue||'';
  document.getElementById('qm-clue').classList.remove('visible');
  document.getElementById('clue-toggle').textContent = 'Show clue';
  document.getElementById('clue-toggle').style.display = q.clue ? 'inline' : 'none';
  document.getElementById('mic-hint').textContent = '';
  document.getElementById('mic-hint').classList.remove('error');
  quizState.spokenAnswer = '';

  // Check if the user already has a sufficiently correct answer (score >= 0.65)
  const node = (DATA?.nodes || []).find(n => n.id === q.node_id);
  const prevStrong = (node?.reviews || [])
    .slice()
    .reverse()
    .find(rv => rv.question === q.question && rv.answer && rv.answer.trim() && rv.answer.trim() !== '[explained]' && (rv.score || 0) >= 0.65);

  const userWordsEl = document.getElementById('qm-user-words');
  const refDetailsEl = document.getElementById('qm-ref-details');
  const fbEl = document.getElementById('llm-feedback');

  if (prevStrong) {
    userWordsEl.style.display = 'block';
    userWordsEl.innerHTML = `<div class="user-words-meta"><span>Your last answer</span><span>${escapeHtml(scoreLabel(prevStrong.score))}</span></div><div>${escapeHtml(prevStrong.answer)}</div>`;
    if (refDetailsEl) refDetailsEl.open = false;
    if (prevStrong.feedback && prevStrong.feedback.trim()) {
      fbEl.textContent = prevStrong.feedback;
      fbEl.style.display = 'block';
    } else {
      fbEl.style.display = 'none';
    }
  } else {
    userWordsEl.style.display = 'none';
    userWordsEl.innerHTML = '';
    if (refDetailsEl) refDetailsEl.open = true;
    fbEl.style.display = 'none';
  }

  // Reset back face
  document.getElementById('qm-flip').classList.remove('flipped');
  document.getElementById('qm-canonical').textContent = q.answer || '(no reference answer recorded)';
  document.getElementById('qm-eval-status').textContent = 'Recorded';
  document.getElementById('qm-eval-status').className = 'qm-eval-status';
  document.getElementById('llm-next').classList.remove('visible');
  const rq = document.getElementById('rocky-quote');
  if (rq) { rq.style.display = 'none'; rq.textContent = ''; }

  document.getElementById('quiz-body').style.display='flex';
  document.getElementById('quiz-body').style.flexDirection='column';
  document.getElementById('quiz-body').style.gap='12px';
  document.getElementById('quiz-summary').classList.remove('visible');
}

function toggleClue() {
  const clue = document.getElementById('qm-clue');
  const showing = clue.classList.toggle('visible');
  document.getElementById('clue-toggle').textContent = showing ? 'Hide clue' : 'Show clue';
}

async function selfAssess(score) {
  const q = quizState.questions[quizState.current];
  quizState.scores.push(score);
  quizState.totalScore += score;

  if (quizState.spokenAnswer) {
    const userWordsEl = document.getElementById('qm-user-words');
    userWordsEl.style.display = 'block';
    userWordsEl.innerHTML = `<div class="user-words-meta"><span>Your spoken answer</span><span>${escapeHtml(scoreLabel(score))}</span></div><div>${escapeHtml(quizState.spokenAnswer)}</div>`;
  }

  // Flip card and show recorded score on the back face. POST in the background.
  document.getElementById('qm-flip').classList.add('flipped');
  const status = document.getElementById('qm-eval-status');
  status.textContent = `Recorded · ${scoreLabel(score)}`;
  status.className = 'qm-eval-status done';
  showRockyQuoteForScore(score);
  document.getElementById('llm-next').classList.add('visible');

  try {
    const resp = await fetch('/api/quiz/assess', {
      method:'POST', headers:{'Content-Type':'application/json'},
      body: JSON.stringify({
        node_id: q.node_id,
        score,
        question: q.question,
        answer: quizState.spokenAnswer || '',
      })
    });
    if (!resp.ok) {
      status.textContent = `Save failed (HTTP ${resp.status}) — please retry`;
      status.className = 'qm-eval-status';
    }
  } catch (_) {
    status.textContent = 'Save failed (offline) — please retry';
    status.className = 'qm-eval-status';
  }
}

function nextQuestion() {
  quizState.current++;
  if (quizState.current >= quizState.questions.length) {
    showQuizSummary();
  } else {
    showQuizQuestion();
  }
}

// Nav arrows in the quiz meta — let the user skim the bank without having
// to score every question first. Forward on the last index falls through
// to the summary, same as nextQuestion.
function quizNavPrev() {
  if (!quizState || quizState.current === 0) return;
  quizState.current--;
  showQuizQuestion();
}
function quizNavNext() {
  if (!quizState) return;
  if (quizState.current >= quizState.questions.length - 1) { showQuizSummary(); return; }
  quizState.current++;
  showQuizQuestion();
}

function showQuizSummary() {
  const {scores} = quizState;
  const avg = scores.length ? scores.reduce((a,b)=>a+b,0)/scores.length : 0;
  const best = scores.length ? Math.max(...scores) : 0;
  document.getElementById('qs-stats').innerHTML = `
    <div class="qs-stat"><b>${scores.length}</b>reviewed</div>
    <div class="qs-stat"><b>${Math.round(avg*100)}%</b>avg score</div>
    <div class="qs-stat"><b>${Math.round(best*100)}%</b>best</div>`;
  // Rocky's parting quote — bank choice depends on how many topics landed.
  const sumQuote = pickRockyQuote(scores.length >= 5 ? 'session_done_many' : 'session_done_few');
  const sumEl = document.getElementById('rocky-summary-quote');
  if (sumEl) {
    if (sumQuote) { sumEl.textContent = sumQuote; sumEl.style.display = 'block'; }
    else { sumEl.style.display = 'none'; }
  }
  document.getElementById('quiz-body').style.display='none';
  document.getElementById('quiz-summary').classList.add('visible');
}

// Rocky-quote helpers — banks come from /api/data via DATA.personality.
// picks[]+enabled gate; falls back to null when personality is off.
function pickRockyQuote(kind) {
  const banks = (DATA && DATA.personality) || {};
  if (!banks.enabled) return null;
  const arr = banks[kind] || [];
  if (!arr.length) return null;
  return arr[Math.floor(Math.random() * arr.length)];
}
function pickRockyQuoteForScore(score) {
  const kind = score >= 0.85 ? 'correct'
             : score >= 0.5  ? 'partial'
             : score >= 0.2  ? 'failed'
             :                  'skipped';
  return pickRockyQuote(kind);
}
function showRockyQuoteForScore(score) {
  const text = pickRockyQuoteForScore(score);
  const el = document.getElementById('rocky-quote');
  if (!el) return;
  if (text) { el.textContent = text; el.style.display = 'block'; }
  else { el.style.display = 'none'; }
}

async function closeQuiz() {
  document.getElementById('quiz-overlay').classList.remove('visible');
  quizState = null;
  await refreshData();
}

// Close quiz on overlay click
document.getElementById('quiz-overlay').addEventListener('click', e => {
  if (e.target===document.getElementById('quiz-overlay')) closeQuiz();
});

// ══════════════════════════════════════════════════════════
// DASHBOARD TAB
// ══════════════════════════════════════════════════════════
function drawIqSparkline(svg, rawValues, color) {
  if (!svg) return;
  while (svg.firstChild) svg.removeChild(svg.firstChild);
  const values = (rawValues || []).map(v => v == null ? null : Number(v));
  const valid = values.filter(v => v != null && Number.isFinite(v));
  if (valid.length < 2) {
    const t = svgEl('text', { x: 4, y: 18, class: 'iq-spark-empty' });
    // Sparklines need ≥3 daily snapshots to show a meaningful trend (today,
    // yesterday, the day before — the slope is ambiguous before that).
    t.textContent = valid.length === 0
      ? 'no daily snapshots yet — at least 3 days of usage needed for a trend'
      : `1 of 3 daily snapshots — come back in ${valid.length === 1 ? 2 : 1} day${valid.length === 1 ? 's' : ''}`;
    svg.appendChild(t);
    return;
  }
  const W = svg.clientWidth || 280, H = svg.clientHeight || 32;
  svg.setAttribute('viewBox', `0 0 ${W} ${H}`);
  const PADX = 2, PADY = 4;
  const lo = 0, hi = 100; // IQ is always 0..100 — keep axis stable so changes are comparable
  const xs = values.length;
  const xAt = (i) => PADX + (xs <= 1 ? 0 : (W - 2 * PADX) * (i / (xs - 1)));
  const yAt = (v) => H - PADY - (H - 2 * PADY) * ((v - lo) / (hi - lo));

  // Build segments — split on null gaps so the line doesn't fake-bridge missing days.
  const segs = [];
  let cur = [];
  values.forEach((v, i) => {
    if (v == null || !Number.isFinite(v)) {
      if (cur.length) { segs.push(cur); cur = []; }
    } else {
      cur.push([xAt(i), yAt(v)]);
    }
  });
  if (cur.length) segs.push(cur);

  // Filled area under the longest contiguous run, for visual weight.
  const longest = segs.reduce((a, b) => b.length > a.length ? b : a, []);
  if (longest.length >= 2) {
    const area = longest.map(([x, y], i) => (i === 0 ? `M${x},${H - PADY} L${x},${y}` : `L${x},${y}`)).join(' ')
      + ` L${longest[longest.length - 1][0]},${H - PADY} Z`;
    const a = svgEl('path', { d: area, class: 'iq-spark-area', fill: color });
    svg.appendChild(a);
  }

  // Stroke each segment.
  for (const seg of segs) {
    if (seg.length < 2) continue;
    const d = seg.map(([x, y], i) => (i === 0 ? `M${x},${y}` : `L${x},${y}`)).join(' ');
    const path = svgEl('path', { d, class: 'iq-spark-line', stroke: color });
    svg.appendChild(path);
  }

  // Latest-value dot, for emphasis.
  const lastIdx = values.length - 1;
  if (values[lastIdx] != null && Number.isFinite(values[lastIdx])) {
    const dot = svgEl('circle', {
      cx: xAt(lastIdx), cy: yAt(values[lastIdx]), r: 3,
      fill: color, class: 'iq-spark-dot'
    });
    svg.appendChild(dot);
  }
}

function renderDashboard() {
  if (!DATA) return;

  // Rocky IQ — inverse of atrophy. 100% = recent material fully retained;
  // 0% = recent material decayed. Easier to root for "go up" than "go down".
  const iq = Number.isFinite(DATA.rockyIq) ? DATA.rockyIq
           : Math.max(0, Math.min(100, Math.round((1 - Number(DATA.atrophyScore || 0)) * 100)));
  document.getElementById('atrophy-value').textContent = iq + '%';
  document.getElementById('atrophy-fill').style.width = Math.max(2, iq) + '%';
  const meta = iq >= 80 ? 'sharp — recent material is being retained'
             : iq >= 50 ? 'holding — some recent topics are starting to fade'
             : iq >= 30 ? 'slipping — schedule a review session soon'
             : 'fading — recent material is decaying fast, quiz now to recover';
  // Last checkpoint = the most-recent topic added to the PKG. Tells the user
  // how fresh the underlying graph is (the IQ derives from it).
  const ckptList = DATA.recentlyAdded || [];
  const lastCkpt = ckptList.length ? relTime(ckptList[0].created_at) : null;
  const atrophyText = lastCkpt ? `${meta} · last checkpoint ${lastCkpt}` : meta;
  const atrophyMetaEl = document.getElementById('atrophy-meta');
  atrophyMetaEl.textContent = atrophyText;
  // Title attribute carries the full string for hover-tooltip when the
  // ellipsis truncates — the user still sees the whole description on
  // mouse-over even if the tile width can't fit it all on one line.
  atrophyMetaEl.title = atrophyText;

  const rDelta = Number(DATA.rockyIqDelta || 0);
  const rTrendEl = document.getElementById('atrophy-trend');
  if (rDelta > 0)      { rTrendEl.textContent = '↑ ' + rDelta + ' this week'; rTrendEl.className = 'iq-trend up'; }
  else if (rDelta < 0) { rTrendEl.textContent = '↓ ' + (-rDelta) + ' this week'; rTrendEl.className = 'iq-trend down'; }
  else                 { rTrendEl.textContent = '— this week';                  rTrendEl.className = 'iq-trend'; }

  drawIqSparkline(document.getElementById('atrophy-spark'), (DATA.iqHistory || []).map(s => s.rocky_iq), '#7c9ef3');
  drawIqSparkline(document.getElementById('prompt-iq-spark'), (DATA.iqHistory || []).map(s => s.prompt_iq), '#e6a817');

  // Rocky Days + Rocky Streak — engagement counters. Days is the lifetime
  // count of distinct review days; Streak is the consecutive run ending
  // today or yesterday. Both come from the reviews table on the server.
  const days = Math.max(0, parseInt(DATA.rockyDays, 10) || 0);
  document.getElementById('rocky-days-value').textContent = days;
  document.getElementById('rocky-days-meta').textContent =
    days === 0 ? 'no reviews yet — try /rocky-quiz' :
    days === 1 ? 'day reviewed (one down, many to go)' :
                 'days reviewed';

  const streak = Math.max(0, parseInt(DATA.rockyStreak, 10) || 0);
  const streakEl  = document.getElementById('rocky-streak-value');
  const streakTile = document.getElementById('rocky-streak-tile');
  const streakMeta = document.getElementById('rocky-streak-meta');
  // Visual: flame emoji prefix when alive (≥1), greyed out when 0.
  if (streak === 0) {
    streakEl.innerHTML = '<span class="streak-flame">·</span>0';
    streakMeta.textContent = 'start one with /rocky-quiz today';
    streakTile.dataset.state = 'cold';
  } else {
    streakEl.innerHTML = '<span class="streak-flame">🔥</span>' + streak;
    streakMeta.textContent = streak === 1 ? 'day · keep it going tomorrow' : 'consecutive days';
    streakTile.dataset.state = 'hot';
  }

  // PromptIQ — fetched lazily; the tile-paint logic lives in a helper so the
  // modal's own fetch can also refresh the tile and we never end up with a
  // stale "—" while the modal shows live data.
  fetch('/api/prompt-iq').then(r => r.ok ? r.json() : null).then(p => {
    if (p) applyPromptIq(p);
  }).catch(() => { /* endpoint not available — leave defaults */ });

  // Due for review — same card style as the review queue (compact column).
  // Cap at 3 cards: the dashboard is for at-a-glance triage, not the full
  // queue (which lives in the Review Queue tab). The Recently+Due stack
  // shares one column with limited vertical room.
  const dueList = document.getElementById('due-list');
  const due = (DATA.dueForReview || []).slice(0, 3);
  document.getElementById('due-pill').textContent = due.length;
  dueList.classList.add('dash-cards');
  dueList.innerHTML = due.length ? '' : '<div class="empty-msg">Nothing due yet.</div>';
  for (const t of due) {
    dueList.appendChild(makeDashCard(t, /*showDate=*/false));
  }

  // Domain health
  const dh = DATA.domainHealth || [];
  document.getElementById('dh-pill').textContent = dh.length;

  // Strongest = max current avg_recall. Highlights "what you're solid on".
  const strongest = dh.slice().sort((a, b) => (b.avg_recall || 0) - (a.avg_recall || 0))[0];
  paintDomainBadge('domain-strongest', strongest ? strongest.domain : null,
                   strongest ? `${Math.round((strongest.avg_recall || 0) * 100)}%` : null);

  // Most improved = domain whose average review score in the last 14 days
  // is highest above its average in the prior 14 days. Computed client-side
  // from each node's review history. Domains need ≥ 2 recent reviews to
  // qualify so a single lucky review can't carry a domain to the top.
  const improved = computeMostImprovedDomain(DATA.nodes || []);
  paintDomainBadge('domain-improved', improved ? improved.domain : null,
                   improved ? `+${Math.round(improved.delta * 100)}%` : null);

  const dhEl = document.getElementById('domain-bars');
  dhEl.innerHTML = dh.length ? '' : '<div class="empty-msg">No domain data yet.</div>';
  for (const d of dh) {
    const r = Math.round((d.avg_recall || 0) * 100);
    const colour = DOMAIN_COLORS[d.domain] || '#607d8b';
    const row = document.createElement('div');
    row.className = 'domain-bar';
    row.innerHTML = `<span class="db-name" title="${escapeHtml(d.domain)} · ${d.count} topics">${escapeHtml(d.domain)}</span>
      <div class="db-track"><div class="db-fill" style="width:${r}%;background:${colour}"></div></div>
      <span class="db-pct">${r}%</span>`;
    dhEl.appendChild(row);
  }

  // Recently added — date header per cluster + queue-style cards under it.
  // Capped at 3 to match Due — Recently+Due share one stacked column.
  const ra = (DATA.recentlyAdded || []).slice(0, 3);
  document.getElementById('recent-pill').textContent = ra.length;
  const raEl = document.getElementById('recent-list');
  raEl.classList.add('dash-cards');
  raEl.innerHTML = ra.length ? '' : '<div class="empty-msg">No new topics yet.</div>';
  let lastDate = null;
  for (const t of ra) {
    const d = (t.created_at || '').slice(0, 10);
    if (d && d !== lastDate) {
      const hdr = document.createElement('div');
      hdr.className = 'dl-date';
      hdr.textContent = d;
      raEl.appendChild(hdr);
      lastDate = d;
    }
    raEl.appendChild(makeDashCard(t, /*showDate=*/false));
  }

  // Projects section (cards + chord + domain mix + timeline) — moved here
  // from the standalone Projects tab. renderProjects is defined below.
  if (typeof renderProjects === 'function') renderProjects();
}

function quizOne(nodeId, topic) {
  // Single-topic quiz path: just launch — no need to mutate selection state.
  startQuizNodes([nodeId]);
}

// Compact queue-style card used in the dashboard's Recently / Due tiles.
// Mirrors the review-queue card markup (same .queue-card class) so look and
// tooltip strings stay consistent across the app.
function makeDashCard(n, showDate) {
  const r = Math.round((n.recall_now || 0) * 100);
  const cls = r < 40 ? 'bad' : r < 70 ? 'warn' : 'ok';
  const trend = n.classification === 'gap' ? '↓↓' : n.classification === 'stale' ? '↓' : '·';
  const trendTitle = n.classification === 'gap' ? 'Gap — recall under 40%, prioritise this'
                   : n.classification === 'stale' ? 'Fading — recall under 70%, due for review'
                   : 'Known — recall ≥ 70%';
  const enc = (n.encounter_count && n.encounter_count > 1)
    ? `<span class="qc-enc" title="Seen in ${n.encounter_count} commits/sessions">×${n.encounter_count}</span>`
    : '';
  const grace = n.in_grace_period
    ? `<span class="qc-grace" title="48h grace period — newly extracted topic, does not penalize Rocky IQ until reviewed or 48h elapse">⏳ new</span>`
    : '';
  const dateLine = showDate && n.created_at
    ? `<span class="qc-last" title="Date added to the PKG">${escapeHtml(n.created_at)}</span>` : '';
  const card = document.createElement('div');
  card.className = 'queue-card';
  card.setAttribute('role', 'button');
  card.setAttribute('tabindex', '0');
  card.onclick = () => quizOne(n.id, n.topic);
  card.onkeydown = (ev) => { if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); quizOne(n.id, n.topic); } };
  card.innerHTML = `
    <button class="qc-discard" title="Discard — moves to Recycle Bin"
      data-id="${escapeHtml(n.id)}" data-topic="${escapeHtml(n.topic)}"
      onclick="qcDiscardClick(event, this)">×</button>
    <span class="qc-topic" title="${escapeHtml(n.topic)}">${escapeHtml(n.topic)}</span>
    <span class="qc-meta">
      <span class="qc-domain" title="Knowledge domain">${escapeHtml(n.domain || 'Other')}</span>
      <span class="qc-repo" title="Project where this topic surfaced">${escapeHtml(n.repo || '—')}</span>
      ${enc}
      ${grace}
      <span class="qc-recall ${cls}" title="Current recall (retrievability × mastery)">${r}%</span>
      <span class="qc-reviews" title="Total review count">↻ ${n.review_count || 0}</span>
      <span class="qc-trend" title="${escapeHtml(trendTitle)}">${trend}</span>
    </span>
    ${dateLine}`;
  return card;
}

// Set a domain badge's chip text + the card's left-stripe colour based
// on a domain name. Pass null/empty to reset to a placeholder dash.
// Trend (e.g. "+12%") is optional and renders in muted text after the
// domain name.
function paintDomainBadge(containerId, domain, trend) {
  const container = document.getElementById(containerId);
  if (!container) return;
  const chip = container.querySelector('.db-chip');
  if (!chip) return;
  if (!domain) {
    chip.textContent = '—';
    chip.dataset.domain = '';
    container.style.removeProperty('--domain-colour');
    return;
  }
  const colour = DOMAIN_COLORS[domain] || '#7c9ef3';
  chip.dataset.domain = domain;
  // Colour lives on the card so the left stripe picks it up via the
  // --domain-colour variable; the chip inside is plain paper-coloured
  // text now that the card carries the domain identity visually.
  container.style.setProperty('--domain-colour', colour);
  chip.textContent = '';
  chip.appendChild(document.createTextNode(domain));
  if (trend) {
    const t = document.createElement('span');
    t.className = 'db-chip-trend' + (trend.startsWith('+') ? ' up' : '');
    t.textContent = trend;
    chip.appendChild(t);
  }
}

// Find the domain whose average review score in the last 14 days is
// highest above its average in the prior 14 days. Looks at every node's
// reviews[] so it doesn't need a server-side index. Domains with fewer
// than 2 reviews in the recent window are ignored — one lucky review
// shouldn't crown a domain.
function computeMostImprovedDomain(nodes) {
  const now = Date.now();
  const DAY = 24 * 60 * 60 * 1000;
  const recentStart = now - 14 * DAY;
  const priorStart  = now - 28 * DAY;
  // Aggregate per-domain sums. recent / prior each have {sum, count}.
  const agg = {};
  for (const n of nodes) {
    const dom = n.domain || 'Other';
    if (!Array.isArray(n.reviews) || n.reviews.length === 0) continue;
    if (!agg[dom]) agg[dom] = { recentSum: 0, recentN: 0, priorSum: 0, priorN: 0 };
    const a = agg[dom];
    for (const r of n.reviews) {
      const ts = Date.parse(r.date || '');
      if (Number.isNaN(ts)) continue;
      const s = Number(r.score);
      if (!Number.isFinite(s)) continue;
      if (ts >= recentStart) {
        a.recentSum += s; a.recentN += 1;
      } else if (ts >= priorStart) {
        a.priorSum += s; a.priorN += 1;
      }
    }
  }
  let best = null;
  for (const [domain, a] of Object.entries(agg)) {
    if (a.recentN < 2) continue; // need a meaningful recent sample
    const recentAvg = a.recentSum / a.recentN;
    // If the prior window has no data, treat it as 0 so any recent
    // success shows as an improvement (you started studying it).
    const priorAvg = a.priorN > 0 ? a.priorSum / a.priorN : 0;
    const delta = recentAvg - priorAvg;
    if (delta <= 0) continue;
    if (!best || delta > best.delta) best = { domain, delta, recentAvg, priorAvg };
  }
  return best;
}

// Single source of truth for painting the PromptIQ dashboard tile from a
// /api/prompt-iq response. Called from both renderDashboard's initial fetch
// and openPromptIqModal's fetch, so opening the modal also self-heals the
// tile if the dashboard render somehow skipped it (race, missed tab event).
function applyPromptIq(p) {
  if (!p) return;
  LATEST_PROMPT_IQ = p;
  const cur = Number(p.current);
  const v = Number.isFinite(cur) ? Math.max(0, Math.min(100, cur)) : 0;
  const valueEl = document.getElementById('prompt-iq-value');
  const fillEl  = document.getElementById('prompt-iq-fill');
  const trendEl = document.getElementById('prompt-iq-trend');
  const metaEl  = document.getElementById('prompt-iq-meta');
  if (!valueEl) return;              // dashboard tab not loaded yet
  valueEl.textContent = v;
  if (fillEl) fillEl.style.width = Math.max(2, v) + '%';
  const d = Number(p.delta) || 0;
  if (trendEl) {
    if (d > 0)      { trendEl.textContent = '↑ ' + d + ' this week'; trendEl.className = 'iq-trend up'; }
    else if (d < 0) { trendEl.textContent = '↓ ' + (-d) + ' this week'; trendEl.className = 'iq-trend down'; }
    else            { trendEl.textContent = '— this week';            trendEl.className = 'iq-trend'; }
  }
  if (metaEl) {
    const n = Number(p.sample_size) || 0;
    const base = n === 0 ? 'no prompts logged yet — run "rocky install all" to enable prompt logging'
               : v >= 70 ? `directing well · ${n} prompt${n === 1 ? '' : 's'} sampled`
               : v >= 40 ? `building the habit · ${n} prompt${n === 1 ? '' : 's'} sampled`
               :           `lots of room to grow · ${n} prompt${n === 1 ? '' : 's'} sampled`;
    const rescored = relTime(p.last_rescored_at);
    const full = rescored ? `${base} · last rescored ${rescored}` : base;
    metaEl.textContent = full;
    // Hover-tooltip with full text when the ellipsis truncates.
    metaEl.title = full;
  }
}

// PromptIQ recent-prompts modal — opened from the dashboard tile.
// Pulls from the cached /api/prompt-iq response when available, otherwise
// re-fetches. Each row is collapsed to two lines by default; clicking
// expands to the full prompt.
function _piqScoreClass(score) {
  if (score >= 70) return 'great';
  if (score >= 50) return 'ok';
  if (score >= 30) return 'warn';
  return 'bad';
}
function renderPromptIqModal(p) {
  const body = document.getElementById('piq-body');
  const sub = document.getElementById('piq-sub');
  if (!p) { body.innerHTML = '<div class="piq-empty">Loading…</div>'; return; }
  const recent = p.recent || [];
  if (recent.length === 0) {
    sub.textContent = 'no prompts logged yet';
    body.innerHTML = '<div class="piq-empty">Run <code>rocky install all</code> in your project to start logging prompts across Antigravity (AGY), Claude Code, or OpenCode.</div>';
    return;
  }
  const rescored = relTime(p.last_rescored_at);
  const subBase = `${recent.length} of ${p.sample_size} prompts in the last 7 days · avg ${p.current}`;
  sub.textContent = rescored ? `${subBase} · last rescored ${rescored}` : subBase;
  body.innerHTML = recent.map(r => {
    const score = (r.llm_score != null) ? r.llm_score : r.heuristic_score;
    const cls = _piqScoreClass(score);
    const ts = (r.ts || '').slice(0, 16).replace('T', ' ');
    const isLlm = r.llm_score != null;
    const badge = isLlm
      ? '<span class="piq-llm-badge" title="Rescored by an agent against the rubric — trust this number">LLM</span>'
      : '<span class="piq-llm-badge heuristic" title="Heuristic score only — no agent rescore yet, treat as a conservative estimate">heuristic</span>';
    const fb = r.feedback ? `<div class="piq-feedback">${escapeHtml(r.feedback)}</div>` : '';
    return `<div class="piq-row collapsed" onclick="this.classList.toggle('collapsed')">
      <div class="piq-meta">
        <span class="piq-score ${cls}">${score}</span>
        ${badge}
        <span>${escapeHtml(ts)}</span>
        <span>${escapeHtml(r.source || '—')}</span>
      </div>
      <div class="piq-prompt">${escapeHtml(r.prompt || '')}</div>
      ${fb}
    </div>`;
  }).join('');
}

// Compact relative-time helper for "last rescored Xm ago" / "12h ago" etc.
// Tolerates the SQLite ISO-ish format ("2026-05-07 17:24:12.721871...") by
// splitting on the space + dropping any sub-second fraction.
function relTime(iso) {
  if (!iso) return null;
  const clean = String(iso).replace(' ', 'T').replace(/\.\d+/, '');
  const t = Date.parse(clean);
  if (!Number.isFinite(t)) return null;
  const sec = Math.max(0, Math.floor((Date.now() - t) / 1000));
  if (sec < 60)    return 'just now';
  if (sec < 3600)  return Math.floor(sec / 60) + 'm ago';
  if (sec < 86400) return Math.floor(sec / 3600) + 'h ago';
  return Math.floor(sec / 86400) + 'd ago';
}
function openPromptIqModal() {
  const overlay = document.getElementById('piq-overlay');
  overlay.classList.add('visible');
  renderPromptIqModal(LATEST_PROMPT_IQ);
  // Always refetch on open — the modal is the only path that guarantees
  // the tile gets a value, since the dashboard render's fetch can race.
  fetch('/api/prompt-iq').then(r => r.ok ? r.json() : null).then(p => {
    if (!p) return;
    applyPromptIq(p);
    renderPromptIqModal(p);
  }).catch(() => {});
}
function closePromptIqModal(ev) {
  // When called from the overlay's click handler, only close on backdrop hits.
  if (ev && ev.target && ev.target.id !== 'piq-overlay' && ev.currentTarget !== ev.target) return;
  document.getElementById('piq-overlay').classList.remove('visible');
}
window.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') {
    const piq = document.getElementById('piq-overlay');
    if (piq && piq.classList.contains('visible')) closePromptIqModal();
    const pick = document.getElementById('picker-overlay');
    if (pick && pick.classList.contains('visible')) closePickerModal();
  } else if (e.key === '/' && !e.metaKey && !e.ctrlKey && !e.altKey) {
    const tag = (document.activeElement && document.activeElement.tagName || '').toLowerCase();
    if (tag === 'input' || tag === 'textarea' || tag === 'select' || document.activeElement?.isContentEditable) return;
    if (currentTab === 'map') {
      const inp = document.getElementById('map-search');
      if (inp) { e.preventDefault(); inp.focus(); inp.select(); }
    } else if (currentTab === 'queue') {
      const inp = document.getElementById('queue-search');
      if (inp) { e.preventDefault(); inp.focus(); inp.select(); }
    }
  }
});

// Generic picker modal — opened by cross-project topic clicks. Each row
// surfaces a label + sub-line and an `onPick` callback fired on selection.
function showPickerModal(title, sub, rows) {
  document.getElementById('picker-title').textContent = title || '—';
  document.getElementById('picker-sub').textContent = sub || '';
  const body = document.getElementById('picker-body');
  if (!rows || rows.length === 0) {
    body.innerHTML = '<div class="picker-empty">Nothing to show.</div>';
  } else {
    body.innerHTML = '';
    for (const r of rows) {
      const el = document.createElement('div');
      el.className = 'picker-row';
      el.innerHTML = `<span class="picker-label">${escapeHtml(r.label || '')}</span>
        <span class="picker-sub">${escapeHtml(r.sub || '')}</span>`;
      el.onclick = () => { closePickerModal(); if (typeof r.onPick === 'function') r.onPick(); };
      body.appendChild(el);
    }
  }
  document.getElementById('picker-overlay').classList.add('visible');
}
function closePickerModal(ev) {
  if (ev && ev.target && ev.target.id !== 'picker-overlay' && ev.currentTarget !== ev.target) return;
  document.getElementById('picker-overlay').classList.remove('visible');
}

// Click handler for the Domain topics donut — warp to that domain's star
// in the Explorer. pendingWarpTarget is the existing hand-off mechanism
// the map module reads on tab activation.
function warpToDomainByName(name) {
  if (!DATA || !name) return;
  const star = (DATA.nodes || []).find(n => n.kind === 'domain' && n.topic === name);
  if (star) pendingWarpTarget = star.id;
  switchTab('map');
}

// ══════════════════════════════════════════════════════════
// REVIEW QUEUE TAB
// ══════════════════════════════════════════════════════════
function projectsInData() {
  if (!DATA) return [];
  const set = new Set();
  for (const n of DATA.nodes) {
    if (n.kind === 'domain' || n.kind === 'user') continue;
    if (n.repo) set.add(n.repo);
  }
  return [...set].sort((a, b) => a.localeCompare(b));
}

function fillProjectSelect(selectEl) {
  if (!selectEl) return;
  const current = selectEl.value;
  const projects = projectsInData();
  selectEl.innerHTML = '<option value="">All projects</option>' +
    projects.map(p => `<option value="${escapeHtml(p)}">${escapeHtml(p)}</option>`).join('');
  if (projects.includes(current)) selectEl.value = current;
}

function domainsInData() {
  if (!DATA) return [];
  const set = new Set();
  for (const n of DATA.nodes) {
    if (n.kind === 'domain' || n.kind === 'user') continue;
    set.add(n.domain || 'Other');
  }
  return [...set].sort((a, b) => a.localeCompare(b));
}

function fillDomainSelect(selectEl) {
  if (!selectEl) return;
  const current = selectEl.value;
  const domains = domainsInData();
  selectEl.innerHTML = '<option value="">All domains</option>' +
    domains.map(d => `<option value="${escapeHtml(d)}">${escapeHtml(d)}</option>`).join('');
  if (domains.includes(current)) selectEl.value = current;
}

// Zone of Proximal Development map: weak/fading topics (recall < 0.60) that
// share at least one concept edge with a Known topic (recall >= 0.60).
// Returns Map<nodeId, string[]> of connected Known topic names.
function buildFrontierMap() {
  const out = new Map();
  if (!DATA || !DATA.nodes || !DATA.edges) return out;
  const byId = new Map();
  for (const n of DATA.nodes) {
    if (n.kind !== 'domain' && n.kind !== 'user') byId.set(n.id, n);
  }
  for (const e of DATA.edges) {
    const sId = typeof e.source === 'object' ? e.source.id : e.source;
    const tId = typeof e.target === 'object' ? e.target.id : e.target;
    const a = byId.get(sId);
    const b = byId.get(tId);
    if (!a || !b) continue;
    const aKnown = (a.recall_now || 0) >= 0.6;
    const bKnown = (b.recall_now || 0) >= 0.6;
    if (aKnown && !bKnown) {
      const list = out.get(b.id) || [];
      if (!list.includes(a.topic)) list.push(a.topic);
      out.set(b.id, list);
    } else if (bKnown && !aKnown) {
      const list = out.get(a.id) || [];
      if (!list.includes(b.topic)) list.push(b.topic);
      out.set(a.id, list);
    }
  }
  return out;
}

function getFilteredQueueNodes() {
  if (!DATA) return { nodes: [], sortBy: 'recent', frontierMap: new Map() };
  const sortBy  = document.getElementById('queue-sort')?.value || 'recent';
  const filter  = document.getElementById('queue-filter')?.value || 'all';
  const domain  = document.getElementById('queue-domain')?.value || '';
  const project = document.getElementById('queue-project')?.value || '';
  const search  = (document.getElementById('queue-search')?.value || '').trim().toLowerCase();
  const frontierMap = buildFrontierMap();

  let nodes = DATA.nodes.filter(n => n.kind !== 'domain' && n.kind !== 'user');
  if (filter === 'frontier') nodes = nodes.filter(n => frontierMap.has(n.id));
  if (filter === 'due')      nodes = nodes.filter(n => n.recall_now < 0.7);
  if (filter === 'critical') nodes = nodes.filter(n => n.recall_now < 0.4);
  if (filter === 'grace')    nodes = nodes.filter(n => !!n.in_grace_period);
  if (filter === 'known')    nodes = nodes.filter(n => (n.recall_now || 0) >= 0.6);
  if (domain)                nodes = nodes.filter(n => (n.domain || 'Other') === domain);
  if (project)               nodes = nodes.filter(n => (n.repo || '') === project);
  if (search) {
    nodes = nodes.filter(n =>
      (n.topic || '').toLowerCase().includes(search) ||
      (n.description || '').toLowerCase().includes(search) ||
      (n.domain || '').toLowerCase().includes(search) ||
      (n.repo || '').toLowerCase().includes(search)
    );
  }

  if (sortBy === 'recall')        nodes.sort((a, b) => a.recall_now - b.recall_now);
  else if (sortBy === 'frontier') nodes.sort((a, b) => {
    const diff = (frontierMap.get(b.id)?.length || 0) - (frontierMap.get(a.id)?.length || 0);
    return diff !== 0 ? diff : (a.recall_now || 0) - (b.recall_now || 0);
  });
  else if (sortBy === 'recent')   nodes.sort((a, b) => (b.created_at || '').localeCompare(a.created_at || ''));
  else if (sortBy === 'reviews')  nodes.sort((a, b) => (a.review_count || 0) - (b.review_count || 0));
  else if (sortBy === 'alpha')    nodes.sort((a, b) => a.topic.localeCompare(b.topic));

  return { nodes, sortBy, frontierMap };
}

function renderQueue() {
  if (!DATA) return;
  fillProjectSelect(document.getElementById('queue-project'));
  fillDomainSelect(document.getElementById('queue-domain'));
  const { nodes, sortBy, frontierMap } = getFilteredQueueNodes();

  document.getElementById('queue-count').textContent = nodes.length + ' topics';

  // Bucketing — each sort option carries an appropriate group axis so a long
  // list collapses into a few skim-able sections. Keys are sortable strings
  // for stable ordering; labels are user-facing.
  const bucketOf = (n) => {
    if (sortBy === 'frontier') {
      const kCount = frontierMap.get(n.id)?.length || 0;
      const key = String(99 - Math.min(99, kCount)).padStart(2, '0');
      return { key, label: kCount > 0 ? `Adjacent to ${kCount} Known topic${kCount === 1 ? '' : 's'}` : 'Not adjacent to Known' };
    }
    if (sortBy === 'recall') {
      const pct = Math.floor((n.recall_now || 0) * 100);
      const lo = Math.min(95, Math.floor(pct / 5) * 5);
      const hi = Math.min(100, lo + 5);
      return { key: String(lo).padStart(3, '0'), label: `${lo}–${hi}% recall` };
    }
    if (sortBy === 'recent') {
      const d = (n.created_at || '').slice(0, 10);
      return { key: d || '0000', label: d || 'unknown date' };
    }
    if (sortBy === 'reviews') {
      const c = n.review_count || 0;
      const k = c >= 10 ? '10' : String(c).padStart(2, '0');
      return { key: k, label: c >= 10 ? '10+ reviews' : `${c} review${c === 1 ? '' : 's'}` };
    }
    if (sortBy === 'alpha') {
      const ch = ((n.topic || '?').trim()[0] || '?').toUpperCase();
      const k = /[A-Z]/.test(ch) ? ch : '#';
      return { key: k, label: k };
    }
    return { key: '', label: '' };
  };

  // Pre-compute bucket sizes for the header counts.
  const bucketSizes = new Map();
  for (const n of nodes) {
    const k = bucketOf(n).key;
    bucketSizes.set(k, (bucketSizes.get(k) || 0) + 1);
  }

  const table = document.getElementById('queue-table');
  table.innerHTML = '';

  let lastBucketKey = null;
  let bucketGrid = null;
  let bucketIdx = 0;
  const cap = 500;
  for (let i = 0; i < Math.min(nodes.length, cap); i++) {
    const n = nodes[i];
    const b = bucketOf(n);
    if (b.key !== lastBucketKey) {
      lastBucketKey = b.key;
      bucketIdx++;
      const isFirst = bucketIdx === 1;
      const size = bucketSizes.get(b.key) || 0;
      const groupHdr = document.createElement('div');
      groupHdr.className = 'queue-group-header' + (isFirst ? ' open' : '');
      groupHdr.innerHTML =
        `<span class="qg-chev">${isFirst ? '▾' : '▸'}</span>` +
        `<span class="qg-label">${escapeHtml(b.label)}</span>` +
        `<span class="qg-count">${size} topic${size === 1 ? '' : 's'}</span>`;
      table.appendChild(groupHdr);
      const body = document.createElement('div');
      body.className = 'queue-group-body';
      if (!isFirst) body.style.display = 'none';
      table.appendChild(body);
      bucketGrid = document.createElement('div');
      bucketGrid.className = 'queue-cards-grid';
      body.appendChild(bucketGrid);
      groupHdr.addEventListener('click', () => {
        const open = body.style.display !== 'none';
        body.style.display = open ? 'none' : '';
        groupHdr.querySelector('.qg-chev').textContent = open ? '▸' : '▾';
        groupHdr.classList.toggle('open', !open);
      });
    }
    const r = Math.round((n.recall_now || 0) * 100);
    const cls = r < 40 ? 'bad' : r < 70 ? 'warn' : 'ok';
    const trend = n.classification === 'gap' ? '↓↓' : n.classification === 'stale' ? '↓' : '·';
    const trendTitle = n.classification === 'gap' ? 'Gap — recall under 40%, prioritise this'
                     : n.classification === 'stale' ? 'Fading — recall under 70%, due for review'
                     : 'Known — recall ≥ 70%';
    const enc = (n.encounter_count && n.encounter_count > 1)
      ? `<span class="qc-enc" title="Seen in ${n.encounter_count} commits/sessions">×${n.encounter_count}</span>`
      : '';
    const grace = n.in_grace_period
      ? `<span class="qc-grace" title="48h grace period — newly extracted topic, does not penalize Rocky IQ until reviewed or 48h elapse">⏳ new</span>`
      : '';
    // Drop fields whose information is already encoded in the group title
    // for the active sort: dates for "recent" buckets, review counts for
    // "reviews" buckets. Keeps the card scannable.
    const showReviews = sortBy !== 'reviews';
    const showLast    = sortBy !== 'recent';
    const reviewsHtml = showReviews
      ? `<span class="qc-reviews" title="Total review count for this topic">↻ ${n.review_count || 0}</span>`
      : '';
    const lastHtml = showLast
      ? `<span class="qc-last" title="Date of the last review">${escapeHtml(n.last_reviewed || 'never reviewed')}</span>`
      : '';
    const card = document.createElement('div');
    card.className = 'queue-card';
    card.setAttribute('role', 'button');
    card.setAttribute('tabindex', '0');
    card.onclick = () => quizOne(n.id, n.topic);
    card.onkeydown = (ev) => { if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); quizOne(n.id, n.topic); } };
    const knownPeers = frontierMap.get(n.id) || [];
    const frontierHtml = knownPeers.length
      ? `<span class="qc-last" style="color:#1d9e75" title="Connected to Known: ${escapeHtml(knownPeers.join(', '))}">↳ next to ${escapeHtml(knownPeers[0])}${knownPeers.length > 1 ? ` (+${knownPeers.length - 1})` : ''}</span>`
      : '';
    card.innerHTML = `
      <button class="qc-discard" title="Discard — moves to Recycle Bin"
        data-id="${escapeHtml(n.id)}" data-topic="${escapeHtml(n.topic)}"
        onclick="qcDiscardClick(event, this)">×</button>
      <span class="qc-topic" title="${escapeHtml(n.topic)}">${escapeHtml(n.topic)}</span>
      <span class="qc-meta">
        <span class="qc-domain" title="Knowledge domain">${escapeHtml(n.domain || 'Other')}</span>
        <span class="qc-repo" title="Project where this topic surfaced">${escapeHtml(n.repo || '—')}</span>
        ${enc}
        ${grace}
        <span class="qc-recall ${cls}" title="Current recall (retrievability × mastery) — chance you'd answer correctly right now">${r}%</span>
        ${reviewsHtml}
        <span class="qc-trend" title="${escapeHtml(trendTitle)}">${trend}</span>
      </span>
      ${frontierHtml}
      ${lastHtml}`;
    bucketGrid.appendChild(card);
  }
}

function quizFromQueue() {
  if (!DATA) return;
  const { nodes } = getFilteredQueueNodes();
  const ids = nodes.slice(0, 5).map(n => n.id);
  if (ids.length) startQuizNodes(ids);
}

function copyAgentPrompt(mode, topicNames, btn) {
  const quoted = topicNames.map(t => `"${String(t).replace(/"/g, '\\"')}"`).join(' ');
  const cmd = (mode === 'socratic' || mode === 'teacher')
    ? `/rocky-quiz --mode socratic ${quoted}`
    : mode === 'feynman'
      ? `/rocky-quiz --mode feynman ${quoted}`
      : `/rocky-quiz ${quoted}`;
  const finish = () => {
    if (!btn) return;
    const orig = btn.dataset.origLabel || btn.textContent;
    btn.dataset.origLabel = orig;
    btn.textContent = '✓ Copied!';
    setTimeout(() => { btn.textContent = orig; }, 1600);
  };
  if (navigator.clipboard && window.isSecureContext) {
    navigator.clipboard.writeText(cmd).then(finish).catch(() => {
      const ta = document.createElement('textarea');
      ta.value = cmd;
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      try { document.execCommand('copy'); } catch (_) {}
      document.body.removeChild(ta);
      finish();
    });
  } else {
    const ta = document.createElement('textarea');
    ta.value = cmd;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    try { document.execCommand('copy'); } catch (_) {}
    document.body.removeChild(ta);
    finish();
  }
}

function copyQueueAgentPrompt(mode, btn) {
  if (!DATA) return;
  const { nodes } = getFilteredQueueNodes();
  const names = nodes.slice(0, 5).map(n => n.topic);
  if (names.length) copyAgentPrompt(mode, names, btn);
}

// ══════════════════════════════════════════════════════════
// RECYCLE BIN
// ══════════════════════════════════════════════════════════
// Soft-deleted topics live here until restored or permanently deleted.
// State is held in a module-level array so the count badge can refresh
// after every discard/restore/delete without a full data reload.
let RECYCLE_ITEMS = [];

async function loadRecycleBin() {
  const list = document.getElementById('recycle-list');
  list.innerHTML = '<p class="recycle-empty-msg">Loading…</p>';
  try {
    const r = await fetch('/api/recycle-bin');
    if (!r.ok) throw new Error('fetch failed');
    const data = await r.json();
    RECYCLE_ITEMS = data.items || [];
    renderRecycleBin();
  } catch (e) {
    list.innerHTML = '<p class="recycle-empty-msg" style="color:#e74c3c">Failed to load recycle bin.</p>';
  }
}

function renderRecycleBin() {
  const list = document.getElementById('recycle-list');
  const countEl = document.getElementById('recycle-count-label');
  const navCount = document.getElementById('recycle-count');
  const emptyBtn = document.getElementById('recycle-empty-btn');
  const n = RECYCLE_ITEMS.length;
  countEl.textContent = `${n} topic${n === 1 ? '' : 's'}`;
  if (navCount) {
    navCount.textContent = n ? String(n) : '';
    navCount.style.display = n ? '' : 'none';
  }
  emptyBtn.disabled = n === 0;
  if (n === 0) {
    list.innerHTML = '<p class="recycle-empty-msg">Recycle bin is empty.</p>';
    return;
  }
  list.innerHTML = RECYCLE_ITEMS.map(item => {
    const when = relTime(item.discarded_at) || item.discarded_at || '—';
    const created = item.created_at ? `created ${escapeHtml(item.created_at)}` : '';
    const banks = item.question_bank_size
      ? `${item.question_bank_size} question${item.question_bank_size === 1 ? '' : 's'}`
      : '';
    const reviews = item.review_count ? `${item.review_count} review${item.review_count === 1 ? '' : 's'}` : '';
    const metaBits = [
      `<span class="rc-domain">${escapeHtml(item.domain || 'Other')}</span>`,
      `<span class="rc-repo">${escapeHtml(item.repo || 'Other')}</span>`,
      banks ? `<span>${banks}</span>` : '',
      reviews ? `<span>${reviews}</span>` : '',
      created ? `<span>${created}</span>` : '',
      `<span class="rc-when" title="${escapeHtml(item.discarded_at || '')}">discarded ${escapeHtml(when)}</span>`,
    ].filter(Boolean).join('');
    return `<div class="recycle-card" data-id="${escapeHtml(item.id)}">
      <div class="recycle-card-main">
        <div class="recycle-card-topic" title="${escapeHtml(item.topic)}">${escapeHtml(item.topic)}</div>
        <div class="recycle-card-meta">${metaBits}</div>
      </div>
      <div class="recycle-card-actions">
        <button class="recycle-action-btn restore" data-id="${escapeHtml(item.id)}" data-topic="${escapeHtml(item.topic)}" onclick="recycleRestoreClick(this)" title="Restore this topic to your live PKG">↺ Restore</button>
        <button class="recycle-action-btn delete" data-id="${escapeHtml(item.id)}" data-topic="${escapeHtml(item.topic)}" onclick="recycleDeleteClick(this)" title="Permanently delete — cannot be undone">⊘ Delete</button>
      </div>
    </div>`;
  }).join('');
}

async function discardTopic(nodeId, topic, opts) {
  const confirmed = (opts && opts.skipConfirm) || confirm(`Move "${topic}" to the Recycle Bin?\n\nIt will stop appearing in queues and the Explorer. You can restore it later from the Recycle Bin.`);
  if (!confirmed) return false;
  try {
    const r = await fetch('/api/topic/discard', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ node_id: nodeId }),
    });
    if (!r.ok) throw new Error('discard failed');
    await refreshData();
    if (currentTab === 'queue') renderQueue();
    if (currentTab === 'dashboard') renderDashboard();
    if (currentTab === 'recycle') await loadRecycleBin();
    return true;
  } catch (e) {
    alert(`Couldn't discard "${topic}". Try again?`);
    return false;
  }
}

// ── Click adapters ──────────────────────────────────────────────────────────
// All discard/restore/delete buttons read id+topic from data-attrs (set via
// escapeHtml) and route through these handlers. Keeps inline onclick markup
// free of nested-quoting hazards (an earlier JSON.stringify-in-onclick was
// silently breaking the attribute when the topic contained whitespace).

function qcDiscardClick(ev, btn) {
  ev.stopPropagation();
  discardTopic(btn.dataset.id, btn.dataset.topic);
}

async function panelDiscardClick(btn) {
  const ok = await discardTopic(btn.dataset.id, btn.dataset.topic);
  if (ok) {
    document.getElementById('detail-panel').classList.remove('open');
  }
}

function recycleRestoreClick(btn) {
  restoreTopic(btn.dataset.id, btn);
}

function recycleDeleteClick(btn) {
  permanentlyDeleteTopic(btn.dataset.id, btn.dataset.topic, btn);
}

async function restoreTopic(nodeId, btn) {
  if (btn) btn.disabled = true;
  try {
    const r = await fetch('/api/topic/restore', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ node_id: nodeId }),
    });
    if (!r.ok) throw new Error('restore failed');
    await loadRecycleBin();
    await refreshData();
  } catch (e) {
    if (btn) btn.disabled = false;
    alert('Restore failed — try again?');
  }
}

async function permanentlyDeleteTopic(nodeId, topic, btn) {
  if (!confirm(`Permanently delete "${topic}"?\n\nThis removes the topic, its question bank, and its review history. This cannot be undone.`)) return;
  if (btn) btn.disabled = true;
  try {
    const r = await fetch('/api/topic/delete', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ node_id: nodeId }),
    });
    if (!r.ok) throw new Error('delete failed');
    await loadRecycleBin();
  } catch (e) {
    if (btn) btn.disabled = false;
    alert('Permanent delete failed — try again?');
  }
}

async function recycleEmptyAll() {
  if (RECYCLE_ITEMS.length === 0) return;
  if (!confirm(`Permanently delete all ${RECYCLE_ITEMS.length} discarded topics?\n\nThis removes them and their full review history. This cannot be undone.`)) return;
  const ids = RECYCLE_ITEMS.map(i => i.id);
  for (const id of ids) {
    try {
      await fetch('/api/topic/delete', {
        method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ node_id: id }),
      });
    } catch (_) {}
  }
  await loadRecycleBin();
}

// ══════════════════════════════════════════════════════════
// VOICE: push-to-hold mic → /api/transcribe (whisper-cpp)
// ══════════════════════════════════════════════════════════
//
// Backend contract (from voice/server.rs):
//   POST /api/transcribe with raw WAV bytes (PCM 16 kHz mono).
//   200 → { transcript: "..." }
//   400 → browser provider configured — fall back to Web Speech API
//   422 → empty audio
//   502 → whisper-cli not installed (surface install hint)
//   503 → voice.provider = "off"
//
// Capture flow:
//   1. mousedown → request mic, AudioContext at 16 kHz, ScriptProcessor captures
//      Float32 chunks into a buffer until release.
//   2. mouseup → encode buffer as a 16-bit PCM WAV blob, POST to /api/transcribe.
//   3. Insert transcript at the textarea cursor.
let micState = { stream: null, ctx: null, source: null, processor: null, buffers: [], sampleRate: 16000, opts: null };

// Optional second arg is an opts object: { btn, hint, onTranscript }. Defaults
// preserve the original quiz-modal behaviour: target #mic-btn / #mic-hint and
// insert into #llm-answer textarea.
async function startMic(ev, opts) {
  if (ev) ev.preventDefault();
  opts = opts || {};
  const btn = opts.btn || document.getElementById('mic-btn');
  const hint = opts.hint || document.getElementById('mic-hint');
  if (!btn) return;
  if (btn.classList.contains('recording') || btn.classList.contains('transcribing')) return;

  if (hint) { hint.classList.remove('error'); hint.textContent = ''; }
  try {
    micState.stream = await navigator.mediaDevices.getUserMedia({
      audio: { channelCount: 1, sampleRate: 16000, echoCancellation: true, noiseSuppression: true }
    });
  } catch (e) {
    if (hint) { hint.classList.add('error'); hint.textContent = 'Mic blocked — grant microphone permission and try again.'; }
    return;
  }

  micState.ctx = new (window.AudioContext || window.webkitAudioContext)({ sampleRate: 16000 });
  micState.sampleRate = micState.ctx.sampleRate;
  micState.source = micState.ctx.createMediaStreamSource(micState.stream);
  micState.processor = micState.ctx.createScriptProcessor(4096, 1, 1);
  micState.buffers = [];
  micState.processor.onaudioprocess = (e) => {
    micState.buffers.push(new Float32Array(e.inputBuffer.getChannelData(0)));
  };
  micState.source.connect(micState.processor);
  micState.processor.connect(micState.ctx.destination);
  micState.opts = { btn, hint, onTranscript: opts.onTranscript };

  btn.classList.add('recording');
  if (hint) hint.textContent = 'Listening… release to transcribe';
}

async function stopMic(ev) {
  if (ev) ev.preventDefault();
  const opts = micState.opts || {};
  const btn = opts.btn || document.getElementById('mic-btn');
  const hint = opts.hint || document.getElementById('mic-hint');
  if (!btn || !btn.classList.contains('recording')) return;
  btn.classList.remove('recording');
  btn.classList.add('transcribing');
  if (hint) hint.textContent = 'Transcribing…';

  try { micState.processor.disconnect(); } catch {}
  try { micState.source.disconnect(); } catch {}
  try { micState.stream.getTracks().forEach(t => t.stop()); } catch {}
  try { await micState.ctx.close(); } catch {}

  const wav = encodeWAV(micState.buffers, micState.sampleRate, 16000);
  micState.buffers = [];

  if (wav.byteLength <= 44) {
    btn.classList.remove('transcribing');
    if (hint) { hint.classList.add('error'); hint.textContent = 'Nothing recorded — hold the button while speaking.'; }
    return;
  }

  try {
    const r = await fetch('/api/transcribe', {
      method: 'POST',
      headers: { 'Content-Type': 'audio/wav' },
      body: wav,
    });
    if (!r.ok) {
      const body = await r.text();
      if (hint) hint.classList.add('error');
      if (r.status === 502) {
        if (hint) hint.innerHTML = 'whisper-cli not installed. Run <code>scripts/install-whisper.sh</code> from the repo to set it up.';
      } else if (r.status === 503) {
        if (hint) hint.innerHTML = 'Voice is disabled in your config. See <a href="https://github.com/NVME-git/rocky/blob/main/docs/decisions/0006-voice-architecture.md" target="_blank" rel="noopener">setup docs</a>.';
      } else if (hint) {
        hint.textContent = `Transcribe failed (${r.status}): ${body.slice(0, 160)}`;
      }
      return;
    }
    const data = await r.json();
    const transcript = data.transcript || '';
    if (opts.onTranscript) {
      opts.onTranscript(transcript);
    } else if (quizState) {
      quizState.spokenAnswer = transcript.trim();
      const uw = document.getElementById('qm-user-words');
      if (uw && quizState.spokenAnswer) {
        uw.style.display = 'block';
        uw.innerHTML = `<div class="user-words-meta"><span>Your spoken answer (saved on score)</span></div><div>${escapeHtml(quizState.spokenAnswer)}</div>`;
      }
      if (hint && quizState.spokenAnswer) {
        hint.textContent = 'Heard — now grade yourself below to flip & compare.';
      }
    }
    if (hint && opts.onTranscript) hint.textContent = '';
  } catch (e) {
    if (hint) { hint.classList.add('error'); hint.textContent = 'Network error — is `rocky view` still running?'; }
  } finally {
    btn.classList.remove('transcribing');
  }
}

/// Encode an array of Float32 chunks as a single mono 16-bit PCM WAV.
/// Resamples from `srcRate` → `dstRate` with naive linear interpolation —
/// good enough for speech.
function encodeWAV(chunks, srcRate, dstRate) {
  // Concatenate
  let totalSamples = 0;
  for (const c of chunks) totalSamples += c.length;
  const merged = new Float32Array(totalSamples);
  let offset = 0;
  for (const c of chunks) { merged.set(c, offset); offset += c.length; }

  // Resample
  const resampled = (srcRate === dstRate) ? merged : resampleLinear(merged, srcRate, dstRate);

  // 44-byte WAV header + 16-bit samples
  const numSamples = resampled.length;
  const byteLength = 44 + numSamples * 2;
  const buf = new ArrayBuffer(byteLength);
  const view = new DataView(buf);
  const writeStr = (off, s) => { for (let i = 0; i < s.length; i++) view.setUint8(off + i, s.charCodeAt(i)); };

  writeStr(0, 'RIFF');
  view.setUint32(4, byteLength - 8, true);
  writeStr(8, 'WAVE');
  writeStr(12, 'fmt ');
  view.setUint32(16, 16, true);            // chunk size
  view.setUint16(20, 1, true);             // PCM
  view.setUint16(22, 1, true);             // mono
  view.setUint32(24, dstRate, true);
  view.setUint32(28, dstRate * 2, true);   // byte rate (mono * 16-bit)
  view.setUint16(32, 2, true);             // block align
  view.setUint16(34, 16, true);            // bits per sample
  writeStr(36, 'data');
  view.setUint32(40, numSamples * 2, true);

  let p = 44;
  for (let i = 0; i < numSamples; i++) {
    const s = Math.max(-1, Math.min(1, resampled[i]));
    view.setInt16(p, s < 0 ? s * 0x8000 : s * 0x7FFF, true);
    p += 2;
  }
  return buf;
}

function resampleLinear(input, srcRate, dstRate) {
  const ratio = srcRate / dstRate;
  const outLen = Math.floor(input.length / ratio);
  const out = new Float32Array(outLen);
  for (let i = 0; i < outLen; i++) {
    const srcIdx = i * ratio;
    const lo = Math.floor(srcIdx);
    const hi = Math.min(lo + 1, input.length - 1);
    const frac = srcIdx - lo;
    out[i] = input[lo] * (1 - frac) + input[hi] * frac;
  }
  return out;
}

// ══════════════════════════════════════════════════════════
// SIDEBAR — collapsible with localStorage-backed pin state
// ══════════════════════════════════════════════════════════
const SIDEBAR_KEY = 'rockySidebarCollapsed';

function toggleSidebar() {
  const sb = document.getElementById('sidebar');
  if (!sb) return;
  const collapsed = sb.classList.toggle('collapsed');
  try { localStorage.setItem(SIDEBAR_KEY, collapsed ? '1' : '0'); } catch (_) {}
  applySidebarToggleLook(collapsed);
}

function applySidebarToggleLook(collapsed) {
  const btn = document.getElementById('sidebar-toggle-btn');
  if (!btn) return;
  btn.textContent = collapsed ? '›' : '‹';
  btn.title = collapsed ? 'Expand sidebar' : 'Collapse sidebar';
  btn.setAttribute('aria-expanded', collapsed ? 'false' : 'true');
}

// Restore saved state immediately (sync) so the sidebar doesn't flash open
// before settling into its pinned width.
(function restoreSidebar() {
  let collapsed = false;
  try { collapsed = localStorage.getItem(SIDEBAR_KEY) === '1'; } catch (_) {}
  if (collapsed) document.getElementById('sidebar')?.classList.add('collapsed');
  applySidebarToggleLook(collapsed);
})();

// ══════════════════════════════════════════════════════════
// BOOT
// ══════════════════════════════════════════════════════════
loadData().then(() => {
  // URL-hash routing: open in a specific tab via #map / #queue.
  const initial = (location.hash || '').replace(/^#/, '').toLowerCase();
  const known = new Set(['dashboard', 'map', 'queue']);
  if (known.has(initial) && initial !== currentTab) {
    switchTab(initial);
  }
  // Feedback widgets on dashboard + queue tabs (always present, no data dep).
  const dfb = document.getElementById('dashboard-feedback');
  if (dfb) dfb.innerHTML = renderFeedbackWidget();
  const qfb = document.getElementById('queue-feedback');
  if (qfb) qfb.innerHTML = renderFeedbackWidget();
});
window.addEventListener('hashchange', () => {
  const t = (location.hash || '').replace(/^#/, '').toLowerCase();
  const known = new Set(['dashboard', 'map', 'queue']);
  if (known.has(t) && t !== currentTab) switchTab(t);
});


// Expose handlers for declarative HTML attributes
Object.assign(window, {
  bankDeleteClose,
  bankDeleteConfirm,
  bankDeleteOpen,
  bankMicStart,
  bankMicStop,
  bankScore,
  bankTeachCopyGo,
  closeDetailPanel,
  closePickerModal,
  closePromptIqModal,
  closeQuiz,
  closeTaxPanel,
  copyChartedAgentPrompt,
  copyQueueAgentPrompt,
  feedbackCopy,
  feedbackCopyEmail,
  feedbackMicStart,
  feedbackMicStop,
  feedbackSave,
  feedbackShare,
  nextQuestion,
  onMapSearch,
  openDetailPanel,
  openPromptIqModal,
  panelDiscardClick,
  qcDiscardClick,
  quizChartedTopics,
  quizFromQueue,
  quizNavNext,
  quizNavPrev,
  recycleDeleteClick,
  recycleEmptyAll,
  recycleRestoreClick,
  renderQueue,
  selectGraphNode,
  selfAssess,
  setMapProjectFilter,
  setMapStatusFilter,
  setTimelineMode,
  startMic,
  startQuizNodes,
  stopMic,
  switchTab,
  toggleChartMode,
  toggleClue,
  toggleSidebar,
  warpBack,
  warpHome,
  get DATA() { return DATA; },
});
