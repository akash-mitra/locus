"use strict";
// The server is authoritative. Context, version data and tokens never go to web storage.
const $ = (selector) => document.querySelector(selector);
const app = $("#app"),
  modal = $("#modal"),
  pop = $("#popover");
const esc = (value) =>
  String(value ?? "").replace(
    /[&<>"']/g,
    (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c],
  );
const icon = (name, size = 18) =>
  `<svg aria-hidden="true" width="${size}" height="${size}" class="icon"><use href="/icons.svg#${name}"/></svg>`;
const button = (action, label, ico = "", cls = "btn", id = "") =>
  `<button type="button" class="${cls}" data-action="${action}" data-id="${esc(id)}">${ico ? icon(ico, 17) : ""}${esc(label)}</button>`;
const ib = (action, label, ico, id = "", cls = "") =>
  `<button type="button" class="ib ${cls}" title="${esc(label)}" aria-label="${esc(label)}" data-action="${action}" data-id="${esc(id)}">${icon(ico)}</button>`;
const brand = `<span class="brand"><img src="/mark.svg" alt="" width="36" height="36">Locus</span>`;
const state = {
  page: "vault",
  dim: "",
  params: [],
  dims: [],
  agents: [],
  grants: [],
  logs: [],
  demo: false,
  hosted: false,
  profile: null,
  order: "recent",
  search: "",
  filter: "",
  pageNo: 0,
  open: new Set(),
  logActor: "agents",
};
let noticeTimer,
  refreshId = 0,
  signedIn = false,
  sessionTimer;
function notify(text) {
  const n = $("#notice");
  n.textContent = text;
  n.hidden = false;
  clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => (n.hidden = true), 3300);
}
const locks = new BroadcastChannel("locus-lock");
locks.onmessage = () => login();
function clearPrivateData() {
  document.title = "Locus · Personal context";
  signedIn = false;
  refreshId++;
  clearTimeout(sessionTimer);
  state.params = [];
  state.dims = [];
  state.agents = [];
  state.grants = [];
  state.logs = [];
  state.profile = null;
  state.open.clear();
  state.dim = state.search = state.filter = "";
  state.page = "vault";
  state.pageNo = 0;
  modal.close();
  modal.innerHTML = "";
  pop.hidePopover();
  pop.innerHTML = "";
  $("#notice").hidden = true;
  document.body.className = "";
}
async function api(path, method = "GET", data) {
  const headers = { "X-Locus-Client": "dashboard" };
  if (data !== undefined) headers["Content-Type"] = "application/json";
  const r = await fetch("/api/v1/" + path, {
    method,
    headers,
    body: JSON.stringify(data),
    cache: "no-store",
    redirect: "error",
  });
  if (r.headers.has("x-locus-session-ttl")) {
    clearTimeout(sessionTimer);
    sessionTimer = setTimeout(login, Number(r.headers.get("x-locus-session-ttl")) * 1000);
  }
  state.demo = r.headers.get("x-locus-demo") === "true";
  state.hosted = r.headers.get("x-locus-hosted") === "true";
  if (r.status === 401 && path !== "session") {
    login();
    throw new Error("Sign in to continue.");
  }
  if (!r.ok) {
    const error = (await r.json().catch(() => ({}))).error;
    throw new Error(
      error ||
        (r.status === 413
          ? "Value is too large. Requests are limited to 128 KiB."
          : "Request failed (" + r.status + ")"),
    );
  }
  return r.status === 204 ? null : r.json();
}
function login() {
  clearPrivateData();
  if (state.hosted) {
    app.innerHTML = `<div class="welcome">
      <div class="welcome-bar">${brand}
        <div class="welcome-links"><a href="/docs">Documentation</a>
          <a href="https://github.com/akash-mitra/locus">GitHub ${icon("arrow-up-right", 15)}</a>
        </div>
      </div>
      <main class="welcome-main">
        <section class="welcome-copy">
          <h1>Give your AI the <em>right context.</em></h1>
          <p>Save your preferences, goals and project details in one encrypted vault. Choose what each assistant can read and for how long.</p>
          <a class="btn primary google-login" href="/auth/google">Continue with Google ${icon("arrow-right", 19)}</a>
          <small>Free to use · Your first sign-in creates a private vault</small>
        </section>
        <section class="welcome-example" aria-label="Example of sharing one preference">
          <div class="example-vault">
            <div class="example-heading">${icon("layers", 19)} My context</div>
            <div class="example-fact chosen">
              <span class="dimicon violet">${icon("user-round", 19)}</span>
              <div><small>Writing style</small><strong>Short, plain language</strong></div>
              ${icon("circle-check", 20)}
            </div>
            <div class="example-fact">
              <span class="dimicon blue">${icon("briefcase-business", 19)}</span>
              <div><small>Current project</small><strong>Portfolio redesign</strong></div>
              ${icon("lock-keyhole", 17)}
            </div>
          </div>
          <div class="example-grant">
            <span class="agenticon">${icon("bot", 21)}</span>
            <div><strong>Claude can read your writing style</strong>
              <small>${icon("clock", 14)} For one hour</small></div>
          </div>
        </section>
      </main>
      <footer class="welcome-links"><a href="/privacy">Privacy</a><a href="/terms">Terms</a><a href="/contact">Contact</a></footer>
    </div>`;
    return;
  }
  app.innerHTML = `<main class="login"><section class="login-card">${brand}
    <h1>Unlock your vault</h1>
    <p>Use the owner token from your Locus setup.</p>
    <form id="unlock"><label>Owner token<input type="password" required autocomplete="off" name="token" placeholder="lc_owner_…"></label>
    <div class="error" role="alert"></div>
    <button class="btn primary">Unlock vault ${icon("arrow-right")}</button></form>
    <details><summary>Need a new token?</summary><p>Run <code>locusd rotate-owner</code> on your server, then restart Locus. Save the new token in a password manager.</p></details></section></main>`;
  $("#unlock").onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    try {
      await api("session", "POST", { token: f.elements.token.value.trim() });
      f.reset();
      await refresh();
    } catch (err) {
      f.querySelector(".error").textContent =
        err.message === "Authentication required" ? "That owner token was not recognized." : err.message;
    }
  };
}
async function refresh() {
  const id = ++refreshId;
  const dims = await api("dimensions");
  if (id !== refreshId) return;
  const [params, agents, grants, logs, profile] = await Promise.all([
    api("parameters"),
    api("agents"),
    api("grants"),
    state.page === "logs" ? api("events?limit=1000") : [],
    state.hosted && !signedIn ? api("profile") : state.profile,
  ]);
  if (id !== refreshId) return;
  Object.assign(state, { dims, params, agents, grants, logs, profile });
  if (state.dim && !dims.includes(state.dim)) state.dim = "";
  signedIn = true;

  render();
}
const nav = [
  ["vault", "Context vault", "layers"],
  ["agents", "Agents", "bot"],
  ["logs", "Access logs", "history"],
];
const dimMeta = new Map(
  Object.entries({
    personal: ["user-round", "violet"],
    career: ["briefcase-business", "blue"],
    finance: ["wallet", "green"],
    health: ["heart-pulse", "red"],
    education: ["graduation-cap", "amber"],
    family: ["users-round", "pink"],
    business: ["building-2", "cyan"],
    travel: ["globe", "cyan"],
    work: ["briefcase-business", "blue"],
    home: ["house", "green"],
    learning: ["book-open", "amber"],
  }),
);
const meta = (d) => dimMeta.get(d.split("/")[0]) || ["folder", "slate"];
const title = (s) => s.replace(/[-_]/g, " ").replace(/(^|\s)[a-z]/g, (s) => s.toUpperCase());
const dimensionName = (d) => d.split("/").map(title).join(" / ");
const inDim = (d, root) => !root || d === root || d.startsWith(root + "/");
const dimCount = (d) => state.params.filter((p) => inDim(p.dimension, d)).length;
const date = (s) =>
  s
    ? new Date(s).toLocaleString(undefined, {
        month: "short",
        day: "numeric",
        year: "numeric",
        hour: "numeric",
        minute: "2-digit",
      })
    : "—";
const valText = (v) => (typeof v === "string" ? v : JSON.stringify(v));
// Refuse to silently round large integer identifiers on dashboard edits.
function checkNumbers(value) {
  if (
    typeof value === "number" &&
    (!Number.isFinite(value) || (Number.isInteger(value) && !Number.isSafeInteger(value)))
  ) {
    throw Error("Use a string for large numbers or edit this record with the CLI.");
  }
  if (value && typeof value === "object") Object.values(value).forEach(checkNumbers);
}
const typeOf = (v) => (v === null ? "null" : typeof v === "object" ? "json" : typeof v);
const current = (p) =>
  (!p.valid_from || Date.parse(p.valid_from) <= Date.now()) &&
  (!p.valid_until || Date.now() < Date.parse(p.valid_until));
const active = (g) => !g.revoked_at && (!g.expires_at || Date.now() < Date.parse(g.expires_at));
const activeAgents = () => state.agents.filter((a) => !a.revoked_at);
const grantCovers = (g, p) =>
  active(g) &&
  (g.key ? g.key === p.key && g.dimension === p.dimension : inDim(p.dimension, g.dimension)) &&
  (p.sensitivity === "normal" || g.include_sensitive);
function relative(s) {
  if (!s) return "Never";
  const minutes = Math.floor((Date.now() - Date.parse(s)) / 60000);
  if (minutes < 1) return "Just now";
  if (minutes < 60) return minutes + " min ago";
  if (minutes < 1440) return Math.floor(minutes / 60) + " hr ago";
  if (minutes < 2880) return "Yesterday";
  if (minutes < 14400) return Math.floor(minutes / 1440) + " days ago";
  return new Date(s).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" });
}
function dimensionTag(d) {
  const [ico, c] = meta(d);
  return `<span class="tag ${c}" title="${esc(d)}">${icon(ico, 14)}<span>${esc(dimensionName(d))}</span></span>`;
}
function sensitivity(p) {
  return p.sensitivity === "sensitive"
    ? `<span class="sensitive">${icon("lock-keyhole", 14)}Sensitive</span>`
    : `<span class="standard">${icon("shield-check", 15)}Normal</span>`;
}
function tree(root = "") {
  let result = "";
  const order = ["personal", "finance", "health", "education", "career", "business", "family"];
  const rank = (d) => (order.includes(d) ? order.indexOf(d) : 99);
  for (const d of state.dims
    .filter((d) => d.split("/").slice(0, -1).join("/") === root)
    .sort((a, b) => rank(a) - rank(b))) {
    const [ico, color] = meta(d);
    const children = state.dims.some((x) => x.startsWith(d + "/"));
    const open = state.open.has(d);
    const sel = state.page === "vault" && d === state.dim;
    result += `<div class="dimline ${sel ? "selected" : ""}">
      <button type="button" class="dim" data-action="dimension" data-id="${esc(d)}" title="${esc(d)}">
        <span class="dimicon ${color}">${icon(ico, 18)}</span><span class="truncate">${esc(title(d.split("/").at(-1)))}</span>
        <span class="count">${dimCount(d)}</span></button>
        ${children ? ib("expand", open ? "Collapse" : "Expand", open ? "chevron-down" : "chevron-right", d, "treeToggle") : ""}</div>`;
    if (children && open) result += `<div class="children">${tree(d)}</div>`;
  }
  return result;
}
function shell() {
  const [, name] = nav.find(([id]) => id === state.page);
  const owner = state.demo ? "Alex Morgan" : state.profile?.name || "Vault owner";
  const photo = state.profile?.picture;
  return `<div class="scrim" data-action="sidebar"></div>
    <aside><div class="brandbar">${brand}${ib("sidebar", "Close sidebar", "x", "", "mobile")}</div>
      <nav>${nav.map(([id, text, ico]) => button("page", text, ico, "navlink " + (state.page === id && !state.dim ? "selected" : ""), id)).join("")}</nav>
      <div class="dimhead">Dimensions ${ib("addDim", "Add dimension", "plus")}</div>
      <div class="tree">${tree() || button("addDim", "New dimension", "folder-plus", "navlink")}</div>
      <div class="bottom">
        <a class="navlink docs-link" href="/docs">${icon("book-open", 19)}Documentation</a>
        ${button("connect", "Connect an agent", "plug", "navlink")}
        <button class="profile" data-action="account"><span class="avatar">${state.demo ? "AM" : icon("user-round", 20)}
          ${photo ? `<img src="${esc(photo)}" referrerpolicy="no-referrer" alt="" width="36" height="36">` : ""}</span>
        <span class="truncate" title="${esc(owner)}">${esc(owner)}<small>${state.demo ? "Demo workspace" : "Personal workspace"}</small></span>${icon("chevrons-up-down", 16)}</button>
      </div>
    </aside>
    <div class="main">
    <header>${ib("sidebar", "Toggle sidebar", "panel-left")}<i></i><span class="crumb">Workspace</span>${icon("chevron-right", 15)}
      <strong>${esc(name)}</strong><div class="spacer"></div>
      <button type="button" class="secure" data-action="security">${icon("shield-check", 16)}Vault encrypted</button>
      <i></i>${ib("help", "Help & shortcuts", "circle-help")}
    </header>
    <main id="content"></main></div>`;
}
function header(name, action, label, ico = "plus", other = "") {
  return `<div class="pagehead"><h1>${esc(name)}</h1><div class="actions">${other}${button(action, label, ico, "btn primary")}</div></div>`;
}
// Draw two folded, fine-line surfaces. The view box scales with the stats strip.
function landscape() {
  let paths = "";
  for (let i = 0; i <= 37; i++) {
    const t = i / 37;
    paths += `<path d="M0 ${126 + 70 * t} C130 ${86 - 145 * t} 150 ${132 + 66 * t} 270 ${59 + 77 * t} S410 ${-8 + 180 * t} 550 ${46 - 166 * t}" stroke="url(#slope)"/>`;
  }
  for (let i = 0; i < 32; i++) {
    const t = i / 31;
    paths += `<path d="M50 ${125 + t * 56} C128 ${144 - t * 67} 190 ${21 + 54 * t} 326 ${80 - 8 * t} S466 ${57 + t * 113} 550 ${21 + t * 63}" stroke="url(#ridge)"/>`;
  }
  return `<svg class="terrain" viewBox="0 0 510 124" preserveAspectRatio="none" aria-hidden="true"><defs>
    <linearGradient id="slope"><stop stop-color="#1c977c" stop-opacity="0"/><stop offset=".55" stop-color="#1c977c" stop-opacity=".4"/><stop offset="1" stop-color="#129172" stop-opacity=".58"/></linearGradient>
    <linearGradient id="ridge"><stop stop-color="#389f86" stop-opacity="0"/><stop offset=".55" stop-color="#2b9f86" stop-opacity=".28"/><stop offset="1" stop-color="#23957f" stop-opacity=".47"/></linearGradient></defs><g fill="none" stroke-width=".95">${paths}</g></svg>`;
}
function metrics() {
  return `<section class="metrics">${landscape()}${[
    ["Parameters", "layers", state.params.length],
    ["Dimensions", "folder-tree", state.dims.length],
    ["Active agents", "bot", new Set(state.grants.filter(active).map((g) => g.agent_id)).size],
  ]
    .map(([label, ico, num]) => `<div><span>${icon(ico, 17)}${label}</span><b>${num}</b></div>`)
    .join("")}</section>`;
}
function vault() {
  const d = state.dim;
  const name = d ? dimensionName(d) : "Context vault";
  return (
    header(
      name,
      "addParam",
      "Add parameter",
      "plus",
      d ? ib("manageDim", "Dimension actions", "ellipsis", d) : "",
    ) +
    (d
      ? `<div class="trail">${button("page", "All dimensions", "layers", "link", "vault")}${icon("chevron-right", 14)}<span>${esc(d)} · ${dimCount(d)} parameters</span></div>`
      : metrics()) +
    `<div class="toolbar"><label class="search">${icon("search", 17)}<input type="search" aria-label="Search parameters" id="search" value="${esc(state.search)}" placeholder="Search parameters…"><kbd>/</kbd></label>
    <div class="spacer"></div>${button("filter", "Filter" + (state.filter ? " · 1" : ""), "list-filter", "btn" + (state.filter ? " applied" : ""))}
    ${button("sort", "Sort", "arrow-up-down")}</div><section id="results"></section>`
  );
}
function filtered() {
  const term = state.search.toLowerCase().trim();
  let rows = state.params.filter(
    (p) =>
      inDim(p.dimension, state.dim) &&
      (!term ||
        [p.key, p.dimension, p.provenance, p.sensitivity === "normal" ? valText(p.value) : ""].some((s) =>
          s.toLowerCase().includes(term),
        )),
  );
  if (state.filter)
    rows = rows.filter((p) =>
      state.filter === "inactive"
        ? !current(p)
        : state.filter === p.sensitivity || state.filter === typeOf(p.value),
    );
  const cmp = (a, b) => a.localeCompare(b);
  return rows.sort((a, b) =>
    ({
      recent: () => cmp(b.updated_at, a.updated_at),
      oldest: () => cmp(a.updated_at, b.updated_at),
      key: () => cmp(a.key, b.key),
      dimension: () => cmp(a.dimension, b.dimension) || cmp(a.key, b.key),
    })[state.order](),
  );
}
function keyCell(p) {
  const type = typeOf(p.value);
  return `<div class="key"><span title="${title(type)}" class="type t-${type}">${icon({ string: "case-sensitive", number: "hash", json: "braces", boolean: "toggle-left", null: "minus" }[type], type === "string" ? 20 : 16)}</span><span class="truncate">${esc(p.key)}</span>${current(p) ? "" : `<span class="expired" title="Outside validity period">${icon("clock", 14)}</span>`}</div>`;
}
function empty(ico, label, description, action, text) {
  return `<div class="empty">${icon(ico, 30)}<h2>${esc(label)}</h2><p>${esc(description)}</p>${action ? button(action, text, "", "btn") : ""}</div>`;
}
function results() {
  const rows = filtered(),
    limit = 10;
  state.pageNo = Math.min(state.pageNo, Math.max(0, Math.ceil(rows.length / limit) - 1));
  const start = state.pageNo * limit;
  if (!rows.length) {
    $("#results").innerHTML =
      state.search || state.filter
        ? empty(
            "search",
            "No matches",
            "Try a different key, dimension or filter.",
            "clear",
            "Clear search and filters",
          )
        : !state.dims.length
          ? empty(
              "folder-plus",
              "Create your first dimension",
              "Organize your context into areas like career, health or education.",
              "addDim",
              "Create dimension",
            )
          : empty(
              "layers",
              "No parameters yet",
              "Add your first piece of context to this dimension.",
              "addParam",
              "Add parameter",
            );
    return;
  }
  $("#results").innerHTML =
    `<div class="tablewrap"><table class="params"><thead><tr><th>Key</th><th>Value</th><th>Dimension</th><th>Sensitivity</th><th>Updated</th><th aria-label="Actions"></th></tr></thead><tbody>
    ${rows
      .slice(start, start + limit)
      .map(
        (p) => `<tr data-action="detail" data-id="${p.id}">
    <td><button type="button" class="detail" title="${esc(p.dimension + "/" + p.key)}">${keyCell(p)}</button></td>
    <td>${p.sensitivity === "sensitive" ? `<button class="masked" data-action="reveal" data-id="${p.id}" aria-label="Reveal value for ${esc(p.key)}">•••••••• ${icon("eye", 15)}</button>` : `<span class="value truncate">${esc(valText(p.value) || '""')}</span>`}</td>
    <td>${dimensionTag(p.dimension)}</td><td>${sensitivity(p)}</td>
    <td title="${date(p.updated_at)}">${relative(p.updated_at)}</td>
    <td>${ib("rowMenu", "Actions for " + p.key, "ellipsis", p.id)}</td></tr>`,
      )
      .join("")}</tbody></table></div>
    <div class="pagination"><span>Showing ${start + 1}–${Math.min(rows.length, start + limit)} of ${rows.length} parameters</span>
      <button class="ib" aria-label="Previous page" data-action="prev" ${start ? "" : "disabled"}>${icon("chevron-left", 16)}</button><button class="ib" data-action="next" aria-label="Next page" ${start + limit >= rows.length ? "disabled" : ""}>${icon("chevron-right", 16)}</button></div>`;
}

function render() {
  if (!signedIn) return;
  const scroll = $(".tree")?.scrollTop ?? 0;
  app.innerHTML = shell();
  $(".tree").scrollTop = scroll;
  $("#content").innerHTML =
    state.page === "vault" ? vault() : state.page === "agents" ? agentsPage() : logPage();
  if (state.page === "vault") {
    results();
    $("#search").oninput = (e) => {
      state.search = e.target.value;
      state.pageNo = 0;
      results();
    };
  }
  document.title =
    (state.dim ? dimensionName(state.dim) : nav.find(([id]) => id === state.page)[1]) + " · Locus";
}
function agentsPage() {
  return (
    header("Agents", "addAgent", "Add agent") +
    `<p class="intro">Each agent has its own token and can only read the context you grant.</p>` +
    (state.agents.length
      ? `<div class="cards">${state.agents
          .map((a) => {
            const grants = state.grants.filter((g) => g.agent_id === a.id);
            return `<article><div class="agenthead"><span class="agenticon">${icon("bot", 22)}</span><div class="grow"><h2>${esc(a.name)}</h2>
        <small title="${a.id}">${a.id.slice(0, 8)} · ${a.revoked_at ? "Revoked " + date(a.revoked_at) : "Last used · " + relative(a.last_used_at)}</small></div>
        ${a.revoked_at ? "" : button("grant", "Grant access", "plus", "btn", a.id) + ib("revokeAgent", "Revoke agent", "trash-2", a.id)}</div>
        ${
          grants.length
            ? grants
                .map(
                  (g) => `<div class="grantline">
        ${dimensionTag(g.dimension)}<strong class="truncate">${esc(g.key || "Entire dimension")}</strong><span>${g.include_sensitive ? "Includes sensitive" : "Normal only"}</span>
        <span class="grow right">${g.revoked_at ? "Revoked" : !active(g) ? "Expired" : g.expires_at ? "Until " + date(g.expires_at) : "No expiry"}</span>
        ${active(g) ? button("revokeGrant", "Revoke", "", "link danger", g.id) : ""}</div>`,
                )
                .join("")
            : `<div class="grantline">No access granted</div>`
        }</article>`;
          })
          .join("")}</div>`
      : empty(
          "bot",
          "Connect your first agent",
          "Start with a name, then grant access to a parameter or dimension.",
          "addAgent",
          "Add agent",
        ))
  );
}
function actorName(id) {
  return (
    { owner: "Vault owner", anonymous: "Anonymous" }[id] ||
    (state.agents.find((a) => a.id === id)?.name || "Agent") + " · " + id.slice(0, 8)
  );
}
function logPage() {
  const logs = state.logs.filter(
    (l) =>
      state.logActor === "all" ||
      (state.logActor === "agents"
        ? !["owner", "anonymous"].includes(l.actor)
        : l.actor === state.logActor),
  );
  return (
    header("Access logs", "refresh", "Refresh", "refresh-cw") +
    `<div class="toolbar">
      <select id="logFilter" aria-label="Filter activity by actor">${options([["agents", "Agent activity"], ["all", "All activity"], ["owner", "Vault owner"], ...state.agents.map((a) => [a.id, actorName(a.id)])], state.logActor)}</select>
      <div class="spacer"></div><small>Latest ${state.logs.length} events</small></div>` +
    (logs.length
      ? `<div class="tablewrap logwrap"><table><thead><tr><th>Time</th><th>Actor</th><th>Channel</th><th>Action</th><th>Result</th><th>Items</th></tr></thead>
      <tbody>${logs.map((l) => `<tr data-action="event" data-id="${l.id}"><td><button class="detail">${date(l.at)}</button></td><td>${esc(actorName(l.actor))}</td><td>${esc(l.channel.toUpperCase())}</td><td><code>${esc(l.action)}</code></td><td><span class="tag ${l.outcome === "ok" ? "green" : "amber"}">${esc(l.outcome)}</span></td><td>${l.count}</td></tr>`).join("")}</tbody></table></div>`
      : empty(
          "history",
          "No matching activity",
          "Access requests will appear here.",
          "allLogs",
          "Show all activity",
        ))
  );
}
function menu(anchor, html) {
  pop.innerHTML = html;
  pop.showPopover();
  const box = anchor.getBoundingClientRect();
  const x = Math.min(innerWidth - pop.offsetWidth - 10, Math.max(10, box.right - pop.offsetWidth));
  const y =
    box.bottom + pop.offsetHeight + 12 < innerHeight
      ? box.bottom + 5
      : Math.max(10, box.top - pop.offsetHeight - 5);
  pop.style.left = x + "px";
  pop.style.top = y + "px";
  pop.querySelector("button")?.focus({ preventScroll: true });
}
const item = (action, text, ico, id = "") =>
  button(action, text, ico, "menuitem" + (/delete|revoke/.test(action) ? " danger" : ""), id);
const options = (values, sel) =>
  values
    .map(([v, label]) => `<option value="${esc(v)}" ${v === sel ? "selected" : ""}>${esc(label)}</option>`)
    .join("");
const query = (p) => new URLSearchParams({ dimension: p.dimension, key: p.key });
const field = (label, name, value = "", attrs = "") =>
  `<label>${label}<input name="${name}" value="${esc(value)}" ${attrs}></label>`;
const local = (s) => {
  if (!s) return "";
  const d = new Date(s);
  return new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
};
const details = (rows) =>
  `<dl>${rows.map(([k, v]) => `<dt>${esc(k)}</dt><dd>${esc(v)}</dd>`).join("")}</dl>`;
function show(title, body, foot = "", submit = "", onSubmit = null, danger = false) {
  modal.innerHTML = `<form autocomplete="off"><div class="heading"><h2 id="modal-title">${esc(title)}</h2>${ib("close", "Close", "x")}</div>
    <div class="dialogBody">${body}<div role="alert" class="error"></div></div>
    <footer>${foot}${submit ? `<div class="spacer"></div>${button("close", "Cancel")}<button class="btn ${danger ? "destructive" : "primary"}" type="submit">${esc(submit)}</button>` : ""}</footer></form>`;
  modal.setAttribute("aria-labelledby", "modal-title");
  modal.querySelector("form").onsubmit = async (e) => {
    e.preventDefault();
    if (!onSubmit) return;
    const submit = e.target.querySelector("[type=submit]");
    submit.disabled = true;
    try {
      await onSubmit(Object.fromEntries(new FormData(e.target)), e.target);
    } catch (error) {
      const alertBox = e.target.querySelector(".error");
      alertBox.textContent = error.message;
      alertBox.scrollIntoView({ block: "nearest" });
    } finally {
      submit.disabled = false;
    }
  };
  if (!modal.open) modal.showModal();
  modal.scrollTop = 0;
  (
    modal.querySelector("[autofocus]") ||
    modal.querySelector("input,select,textarea") ||
    modal.querySelector("button")
  )?.focus();
}
modal.onclose = () => {
  if (!modal.open) modal.innerHTML = "";
};
modal.onclick = (e) => {
  if (e.target === modal) {
    const r = modal.getBoundingClientRect();
    if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom)
      modal.close();
  }
};
async function done(msg) {
  modal.close();
  await refresh();
  notify(msg);
}
function confirmDelete(name, message, path, after = () => {}, verb = "Delete") {
  show(
    verb + " " + name + "?",
    `<p>${esc(message)}</p>`,
    "",
    verb,
    async () => {
      await api(path, "DELETE");
      after();
      await done(name + " " + (verb === "Delete" ? "deleted" : "revoked"));
    },
    true,
  );
}
function addDimension(parent = "", thenParam = false) {
  show(
    "Add dimension",
    field(
      "Dimension path",
      "path",
      parent ? parent + "/" : "",
      'required autofocus maxlength="253" placeholder="career or career/goals"',
    ) +
      `<p class="hint">Use lowercase letters, numbers, dots, hyphens or underscores. Separate nested dimensions with a slash.</p>`,
    "",
    "Create dimension",
    async ({ path }) => {
      path = path.trim();
      await api("dimensions", "POST", { path });
      state.dim = path;
      state.page = "vault";
      state.pageNo = 0;
      state.search = state.filter = "";
      path.split("/").reduce((s, b) => {
        const d = s ? s + "/" + b : b;
        state.open.add(d);
        return d;
      }, "");
      await done("Dimension created");
      if (thenParam) edit();
    },
  );
}
function valueField(type, v) {
  if (type === "boolean")
    return `<select name="value">${options(
      [
        ["true", "True"],
        ["false", "False"],
      ],
      String(v),
    )}</select>`;
  if (type === "null") return '<input name="value" value="null" readonly>';
  if (type === "number")
    return `<input name="value" type="number" step="any" required value="${esc(v)}" placeholder="0">`;
  return `<textarea name="value" rows="${type === "json" ? 5 : 3}" ${type === "json" ? 'required placeholder="Enter JSON" spellcheck="false"' : 'placeholder="Enter a value"'}>${esc(v)}</textarea>`;
}
function edit(p) {
  if (!state.dims.length) return addDimension("", true);
  const type = p ? typeOf(p.value) : "string";
  const dim = p?.dimension || state.dim || (state.dims.length === 1 ? state.dims[0] : "");
  show(
    p ? "Edit parameter" : "Add parameter",
    `
    <div class="pair"><label>Dimension<select name="dimension" required ${p ? "disabled" : ""}>${options([["", "Choose dimension"], ...state.dims.map((d) => [d, d])], dim)}</select></label>
    ${field("Key", "key", p?.key, 'required placeholder="preferred_name" maxlength="64" ' + (p ? "readonly" : "autofocus"))}</div>
    <div class="pair"><label>Type<select name="type" id="valueType">${options(
      [
        ["string", "String"],
        ["number", "Number"],
        ["boolean", "Boolean"],
        ["json", "JSON"],
        ["null", "Null"],
      ],
      type,
    )}</select></label>
    <label>Sensitivity<select name="sensitivity">${options(
      [
        ["normal", "Normal"],
        ["sensitive", "Sensitive"],
      ],
      p?.sensitivity,
    )}</select></label></div>
    <label>Value<span id="typedValue">${valueField(type, p ? (type === "string" ? p.value : JSON.stringify(p.value, null, 2)) : "")}</span></label>
    <p class="hint">Never enter passwords, API keys or access tokens.</p>
    ${field("Provenance", "provenance", p?.provenance ?? "Self-reported", 'required maxlength="256"')}
    <details ${p?.valid_from || p?.valid_until ? "open" : ""}><summary>Validity period</summary>
    <div class="pair">${field("Valid from", "from", local(p?.valid_from), 'type="datetime-local"')}${field("Valid until", "until", local(p?.valid_until), 'type="datetime-local"')}</div>
    <p class="hint">Times are local. Leave blank for no limit.</p></details>
    <p id="sharing" class="hint"></p>`,
    "",
    p ? "Save changes" : "Add parameter",
    async (f) => {
      let value = f.value;
      if (f.type !== "string") {
        try {
          value = f.type === "number" ? Number(value) : JSON.parse(value);
        } catch {
          throw Error("Enter valid JSON. Use double quotes for keys and strings.");
        }
        if (f.type === "json" && typeOf(value) !== "json")
          throw Error("Use an object or array for JSON, or choose the matching value type.");
        if (f.type === "number" && !Number.isFinite(value)) throw Error("Enter a finite number.");
      }
      checkNumbers(value);
      const time = (v, orig) => (v === local(orig) ? (orig ?? null) : v ? new Date(v).toISOString() : null);
      const data = {
        value,
        sensitivity: f.sensitivity,
        provenance: f.provenance,
        valid_from: time(f.from, p?.valid_from),
        valid_until: time(f.until, p?.valid_until),
      };
      if (p) await api("parameter?" + query(p), "PUT", { ...data, version: p.version, id: p.id });
      else {
        await api("parameters", "POST", { ...data, dimension: f.dimension, key: f.key.trim() });
        if (!inDim(f.dimension, state.dim)) state.dim = "";
        state.pageNo = 0;
        state.search = state.filter = "";
        state.order = "recent";
      }
      await done(p ? "Changes saved" : "Parameter added");
    },
  );
  $("#valueType").onchange = (e) => {
    $("#typedValue").innerHTML = valueField(e.target.value, "");
  };
  const sharing = () => {
    const el = modal.querySelector("form").elements;
    if (!el.dimension.value) {
      $("#sharing").textContent = "";
      return;
    }
    const grants = state.grants.filter((g) =>
      grantCovers(g, {
        dimension: el.dimension.value,
        key: el.key.value,
        sensitivity: el.sensitivity.value,
      }),
    );
    $("#sharing").textContent = grants.length
      ? "Shared while valid with " + [...new Set(grants.map((g) => actorName(g.agent_id)))].join(", ")
      : "Private to you. No matching access grants.";
  };
  modal.querySelector("form").oninput = sharing;
  sharing();
}
function valueBlock(p) {
  return `<pre>${esc(typeof p.value === "string" ? p.value : JSON.stringify(p.value, null, 2))}</pre>`;
}
function detail(p) {
  const agents = current(p)
    ? [...new Set(state.grants.filter((g) => grantCovers(g, p)).map((g) => actorName(g.agent_id)))]
    : [];
  show(
    p.key,
    `<div class="actions">${dimensionTag(p.dimension)}${sensitivity(p)}</div>${valueBlock(p)}
    ${details([
      ["Type", title(typeOf(p.value))],
      ["Version", p.version],
      ["Provenance", p.provenance],
      ["Last updated", date(p.updated_at)],
      ["Valid from", p.valid_from ? date(p.valid_from) : "No start date"],
      ["Valid until", p.valid_until ? date(p.valid_until) : "No expiry"],
      ["Agent access", agents.join(", ") || "Private"],
    ])}`,
    ib("delete", "Delete parameter", "trash-2", p.id, "danger") +
      button("history", "History", "history", "link", p.id) +
      `<div class="spacer"></div>` +
      button("grantParam", "Share", "bot", "btn", p.id) +
      button("edit", "Edit", "pencil", "btn primary", p.id),
  );
}
async function versions(p) {
  const rows = await api("history?" + query(p));
  show(
    "Version history",
    `<h3>${esc(p.key)}</h3>${rows
      .map(
        (r) => `<section class="revision">
    <strong>Version ${r.version}${r.version === rows[0].version ? " · Current" : ""}</strong><small>${date(r.updated_at)}</small>${valueBlock(r)}
    <p class="hint">${esc(r.provenance)} · ${title(r.sensitivity)} · ${title(typeOf(r.value))}<br>From ${r.valid_from ? date(r.valid_from) : "creation"} until ${r.valid_until ? date(r.valid_until) : "no expiry"}</p>
    </section>`,
      )
      .join("")}`,
    button("detail", "Back to parameter", "chevron-left", "btn", p.id),
  );
}

function addAgent() {
  show(
    "Add agent",
    field("Agent name", "name", "", 'required maxlength="80" placeholder="Research assistant"') +
      `<p class="hint">New agents have no access until you create a grant.</p>`,
    "",
    "Create agent",
    async ({ name }) => {
      const { agent, token } = await api("agents", "POST", { name });
      state.agents.unshift(agent);
      show(
        "Save your agent token",
        `<p>This token identifies ${esc(agent.name)}. Copy it now and keep it in your harness’s secret store. It will only appear once.</p>
      <pre id="token">${esc(token)}</pre>${button("copyToken", "Copy token", "copy")}
      <p>Use the token as a bearer credential with this MCP endpoint.</p><pre>${esc(location.origin)}/mcp</pre>`,
        button("close", "Done") +
          '<div class="spacer"></div>' +
          button("grant", "Grant access", "plus", "btn primary", agent.id),
      );
      state.page = "agents";
      state.dim = "";
      await refresh();
    },
  );
}
function grant(id, p) {
  if (!activeAgents().length) return addAgent();
  if (!state.dims.length)
    return show(
      "Create a dimension first",
      "<p>Add a dimension to your vault before sharing it.</p>",
      button("addDim", "Add dimension", "folder-plus", "btn primary"),
    );
  const d = p?.dimension || state.dim || state.dims[0];
  const targets = state.params;
  show(
    "Grant access",
    `
    <label>Agent<select name="agent_id" required>${options(
      [["", "Choose an agent"], ...activeAgents().map((a) => [a.id, actorName(a.id)])],
      id,
    )}</select></label>
    <label>Dimension<select name="dimension" id="scopeDim">${options(
      state.dims.map((x) => [x, x]),
      d,
    )}</select></label>
    <label>Scope<select name="key" id="scopeKey" required></select></label>
    <p class="hint" id="scopeInfo"></p>
    <label>Expires<select name="duration" id="expires">${options(
      [
        ["1", "In 1 hour"],
        ["24", "In 24 hours"],
        ["168", "In 7 days"],
        ["720", "In 30 days"],
        ["custom", "Choose date and time"],
        ["none", "Never"],
      ],
      "24",
    )}</select></label>
    <label hidden id="expiry">Expiration time<input name="expiry" type="datetime-local"></label>
    <label class="check"><input type="checkbox" name="sensitive">Include sensitive values</label>
    <p class="hint">Read-only. Revocation stops future reads. An agent may keep data it has already received.</p>`,
    "",
    "Grant access",
    async (f) => {
      const expires_at =
        f.duration === "none"
          ? null
          : f.duration === "custom"
            ? new Date(f.expiry).toISOString()
            : new Date(Date.now() + Number(f.duration) * 3600000).toISOString();
      await api("grants", "POST", {
        agent_id: f.agent_id,
        parameter_id: targets.find((x) => x.dimension === f.dimension && x.key === f.key)?.id,
        dimension: f.dimension,
        key: f.key === "*" ? null : f.key,
        include_sensitive: !!f.sensitive,
        expires_at,
      });
      await done("Access granted");
    },
  );
  const info = () => {
    $("#scopeInfo").textContent =
      $("#scopeKey").value === "*"
        ? "Includes current and future parameters in this dimension and its subdimensions."
        : "Only this parameter and its future edits.";
  };
  const keys = () => {
    const selected = $("#scopeDim").value;
    $("#scopeKey").innerHTML = options(
      [
        ["", "Choose a scope"],
        ["*", "Entire dimension and descendants"],
        ...targets
          .filter((x) => x.dimension === selected)
          .map((x) => [x.key, x.key + (x.sensitivity === "sensitive" ? " · Sensitive" : "")]),
      ],
      p?.dimension === selected ? p.key : "",
    );
    info();
  };
  keys();
  $("#scopeDim").onchange = keys;
  $("#scopeKey").onchange = info;
  $("#expires").onchange = (e) => {
    $("#expiry").hidden = e.target.value !== "custom";
    $("#expiry input").required = !$("#expiry").hidden;
  };
}
function connection() {
  show(
    "Connect an agent",
    `<p>Use a separate identity for each agent. Create an agent and copy its token to your harness’s secret store, then grant it access.</p>
    <h3>Streamable HTTP endpoint</h3><pre>${esc(location.origin)}/mcp</pre>
    <h3>Codex configuration</h3><pre>[mcp_servers.locus]
url = "${esc(location.origin)}/mcp"
bearer_token_env_var = "LOCUS_AGENT_TOKEN"</pre>
    <p>Set <code>LOCUS_AGENT_TOKEN</code> for the client. Never use your owner token.</p>
    <p><a href="/guide">Setup guides for Claude, Codex, ChatGPT Web and VS Code</a></p>`,
    button("addAgent", "Add agent", "plus", "btn primary"),
  );
}
function navigate(page, dim = "") {
  modal.close();
  document.body.classList.remove("open");
  Object.assign(state, { page, dim, search: "", filter: "", pageNo: 0 });
  window.scrollTo(0, 0);
  render();
  return refresh();
}
async function action(el) {
  const { action: a, id } = el.dataset;
  const p = state.params.find((p) => p.id === id);
  if (pop.matches(":popover-open")) pop.hidePopover();
  switch (a) {
    case "sidebar":
      document.body.classList.toggle(matchMedia("(max-width: 870px)").matches ? "open" : "collapsed");
      break;
    case "page":
      return navigate(id);
    case "dimension":
      state.open.add(id);
      return navigate("vault", id);
    case "expand":
      if (state.open.has(id)) state.open.delete(id);
      else state.open.add(id);
      render();
      break;
    case "refresh":
      await refresh();
      notify("Updated");
      break;
    case "allLogs":
      state.logActor = "all";
      render();
      break;
    case "event": {
      const l = state.logs.find((l) => l.id === id);
      show(
        "Access event",
        details([
          ["Actor", actorName(l.actor)],
          ["Time", date(l.at)],
          ["Channel", l.channel],
          ["Action", l.action],
          ["Outcome", l.outcome],
          ["Items", l.count],
        ]) +
          (l.object_ids.length
            ? "<h3>Objects</h3>" +
              l.object_ids
                .map((id) => {
                  const p = state.params.find((x) => x.id === id);
                  return p
                    ? button("detail", p.dimension + "/" + p.key, "layers", "navlink", id)
                    : `<pre>${esc(id)}</pre>`;
                })
                .join("")
            : "") +
          '<p class="hint">Current names are resolved from the vault. The log stores opaque identifiers.</p>',
        button("close", "Close"),
      );
      break;
    }
    case "addDim":
      return addDimension(id || "");
    case "addParam":
      return edit();
    case "manageDim":
      return menu(
        el,
        item("addDim", "Add subdimension", "folder-plus", id) +
          item("deleteDim", "Delete dimension", "trash-2", id),
      );
    case "deleteDim":
      return confirmDelete(
        "dimension",
        "Only empty dimensions can be removed. Grants for " + id + " will be revoked.",
        "dimensions?" + new URLSearchParams({ path: id }),
      );
    case "prev":
      state.pageNo--;
      results();
      break;
    case "next":
      state.pageNo++;
      results();
      break;
    case "clear":
      state.search = state.filter = "";
      state.pageNo = 0;
      render();
      break;
    case "filter":
    case "sort": {
      const opts =
        a === "filter"
          ? [
              ["", "All parameters"],
              ["normal", "Normal"],
              ["sensitive", "Sensitive"],
              ["inactive", "Outside validity"],
              ...["string", "number", "boolean", "json", "null"].map((t) => [
                t,
                t === "json" ? "JSON" : title(t),
              ]),
            ]
          : [
              ["recent", "Last updated"],
              ["oldest", "Oldest first"],
              ["key", "Key (A–Z)"],
              ["dimension", "Dimension"],
            ];
      return menu(
        el,
        opts
          .map(([v, t]) =>
            item(
              a === "filter" ? "setFilter" : "setSort",
              t,
              v === (a === "filter" ? state.filter : state.order) ? "check" : "",
              v,
            ),
          )
          .join(""),
      );
    }
    case "setFilter":
      state.filter = id;
      state.pageNo = 0;
      render();
      break;
    case "setSort":
      state.order = id;
      state.pageNo = 0;
      render();
      break;
    case "rowMenu":
      return menu(
        el,
        item("detail", "View details", "eye", id) +
          item("edit", "Edit parameter", "pencil", id) +
          item("history", "Version history", "history", id) +
          item("grantParam", "Grant access", "bot", id) +
          item("delete", "Delete", "trash-2", id),
      );
    case "reveal":
      el.innerHTML = `<span class="truncate">${esc(valText(p.value))}</span> ${icon("eye-off", 15)}`;
      el.dataset.action = "hide";
      el.setAttribute("aria-label", "Hide value");
      setTimeout(() => {
        if (el.isConnected) results();
      }, 15000);
      break;
    case "hide":
      results();
      break;
    case "detail":
      return detail(p);
    case "edit":
      return edit(p);
    case "history":
      return versions(p);
    case "delete":
      return confirmDelete(
        "parameter",
        "Permanently delete " +
          p.dimension +
          "/" +
          p.key +
          ", its entire version history and any direct access grants?",
        "parameter?" + query(p) + "&version=" + p.version + "&id=" + p.id,
      );
    case "addAgent":
      return addAgent();
    case "grant":
      return grant(id);
    case "grantParam":
      return grant("", p);
    case "revokeAgent":
      return confirmDelete(
        "agent",
        "This immediately disables the token and all grants for " + actorName(id) + ".",
        "agents/" + id,
        () => {},
        "Revoke",
      );
    case "revokeGrant":
      return confirmDelete(
        "grant",
        "Access through this grant ends immediately. Other overlapping grants will still apply.",
        "grants/" + id,
        () => {},
        "Revoke",
      );
    case "copyToken":
      try {
        await navigator.clipboard.writeText($("#token").textContent);
        el.textContent = "Copied";
      } catch {
        el.textContent = "Select and copy the token above";
      }
      break;
    case "connect":
      return connection();
    case "account":
      return menu(
        el,
        item("security", "Vault security", "shield-check") +
          item("refresh", "Refresh data", "refresh-cw") +
          (state.demo ? "" : item("logout", state.hosted ? "Sign out" : "Lock vault", "log-out")),
      );
    case "security":
      return show(
        "Vault security",
        state.demo
          ? "<p>This disposable demo contains fictional data. Anyone with access to this instance can edit it. Do not enter personal information.</p>"
          : "<p>SQLCipher encrypts this vault and its history. TLS protects the connection. The server holds the database key.</p><p>Agents have read-only access through explicit grants. Sensitive parameters require a separate opt-in.</p>",
        state.demo ? button("close", "Got it") : button("logout", state.hosted ? "Sign out" : "Lock vault", "log-out", "btn primary"),
      );
    case "help":
      return show(
        "Using Locus",
        "<h3>Organize context</h3><p>Add a dimension with the plus beside Dimensions. Use slashes to nest paths, such as <code>career/goals</code>. Open a parameter to see metadata and previous versions.</p><h3>Control access</h3><p>Use Agents to grant or revoke read access. Review requests in Access logs.</p><h3>Keyboard shortcuts</h3>" +
          details([
            ["/", "Search parameters"],
            ["N", "Add parameter"],
            ["Esc", "Close menu or dialog"],
          ]),
        button("connect", "Connect an agent", "plug", "btn primary"),
      );
    case "logout":
      await api("session", "DELETE");
      locks.postMessage("lock");
      login();
      break;
    case "close":
      modal.close();
      break;
  }
}
document.addEventListener("error", (e) => {
  if (e.target.matches(".avatar img")) e.target.remove();
}, true);
document.addEventListener("click", (e) => {
  const el = e.target.closest("[data-action]");
  if (el && !el.disabled) action(el).catch((e) => notify(e.message));
});
document.addEventListener("change", (e) => {
  if (e.target.id === "logFilter") {
    state.logActor = e.target.value;
    render();
  }
});
document.addEventListener("keydown", (e) => {
  if (
    !signedIn ||
    modal.open ||
    e.ctrlKey ||
    e.altKey ||
    e.metaKey ||
    e.target.matches("input,textarea,select")
  )
    return;
  if (e.key === "Escape") document.body.classList.remove("open");
  if (e.key === "/" && $("#search")) {
    e.preventDefault();
    $("#search").focus();
  }
  if (e.key === "n" && state.page === "vault") {
    e.preventDefault();
    edit();
  }
});
window.addEventListener("pageshow", (e) => {
  if (e.persisted) location.reload();
});
refresh().catch((err) => {
  if (!$("#unlock, .welcome"))
    app.innerHTML = `<main class="login"><section class="login-card">${brand}<p>${esc(err.message)}</p><a href="/">Try again</a></section></main>`;
});
