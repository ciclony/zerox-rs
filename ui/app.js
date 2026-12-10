/* ZERO-X — prompt studio (frontend sem framework) */
"use strict";

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));

const invoke = window.__TAURI__?.core?.invoke ?? null;

// `localStorage` pode falhar em file:// ou com armazenamento bloqueado; o app
// continua funcionando com preferências apenas em memória.
const store = {
  get(key) {
    try {
      return localStorage.getItem(key);
    } catch {
      return null;
    }
  },
  set(key, value) {
    try {
      localStorage.setItem(key, value);
    } catch {
      /* sem persistência */
    }
  },
};

const TARGET_HUES = {
  codex: 150,
  claude: 22,
  opencode: 200,
  cursor: 262,
  zcode: 322,
  dsh: 45,
  workbuddy: 190,
  "workbuddy-cn": 6,
  doubao: 210,
};

const state = {
  env: null,
  targets: [],
  mode: store.get("zx-mode") === "targeted" ? "targeted" : "full",
  theme: store.get("zx-theme") || "dark",
  busy: new Set(),
  skills: [],
  skillId: null,
  memory: null,
  mcp: null,
};

/* ------------------------------ util ------------------------------ */

const esc = (value) =>
  String(value ?? "").replace(/[&<>"']/g, (ch) => ({
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    '"': "&quot;",
    "'": "&#39;",
  })[ch]);

const fmt = (n) => new Intl.NumberFormat("pt-BR").format(n ?? 0);

function time() {
  return new Date().toLocaleTimeString("pt-BR", { hour12: false });
}

function toast(message, kind = "info") {
  const el = document.createElement("div");
  el.className = `toast ${kind}`;
  el.textContent = message;
  $("#toasts").appendChild(el);
  setTimeout(() => {
    el.style.transition = "opacity .25s, transform .25s";
    el.style.opacity = "0";
    el.style.transform = "translateX(12px)";
    setTimeout(() => el.remove(), 260);
  }, 4000);
}

function log(kind, message) {
  const body = $("#console-body");
  const line = document.createElement("div");
  line.className = `log-line ${kind}`;
  const tag = { info: "info", ok: "ok", err: "erro", dim: "--" }[kind] || "info";
  line.innerHTML = `<span class="t">${time()}</span><span class="tag">${tag}</span><span class="msg"></span>`;
  line.querySelector(".msg").textContent = message;
  body.appendChild(line);
  body.scrollTop = body.scrollHeight;
}

function setConsole(open) {
  $("#console").classList.toggle("open", open);
  store.set("zx-console", open ? "1" : "0");
}

function status(text) {
  $("#console-status").textContent = text;
}

function applyTheme(theme) {
  state.theme = theme;
  document.documentElement.dataset.theme = theme;
  store.set("zx-theme", theme);
}

/* ------------------------------ modal ------------------------------ */

function showModal({
  title,
  desc = "",
  input = false,
  value = "",
  confirm = "Confirmar",
  danger = false,
}) {
  return new Promise((resolve) => {
    const back = $("#modal");
    const box = $("#modal-input");
    const ok = $("#modal-confirm");
    const cancel = $("#modal-cancel");

    $("#modal-title").textContent = title;
    $("#modal-desc").textContent = desc;
    box.hidden = !input;
    box.value = value;
    ok.textContent = confirm;
    ok.className = `btn ${danger ? "danger-ghost" : "primary"}`;
    back.hidden = false;

    const onKey = (ev) => {
      if (ev.key === "Escape") finish(null);
    };

    const finish = (result) => {
      back.hidden = true;
      document.removeEventListener("keydown", onKey);
      ok.onclick = null;
      cancel.onclick = null;
      box.onkeydown = null;
      back.onmousedown = null;
      resolve(result);
    };

    document.addEventListener("keydown", onKey);

    const submit = () => finish(input ? (box.value.trim() || null) : true);

    ok.onclick = submit;
    cancel.onclick = () => finish(null);
    back.onmousedown = (ev) => {
      if (ev.target === back) finish(null);
    };
    box.onkeydown = (ev) => {
      if (ev.key === "Enter") submit();
      if (ev.key === "Escape") finish(null);
    };
    setTimeout(() => (input ? box.focus() : ok.focus()), 30);
  });
}

/* ------------------------------ navigation ------------------------------ */

function showPage(name) {
  $$(".nav-btn").forEach((btn) => btn.classList.toggle("active", btn.dataset.page === name));
  $$(".page").forEach((page) => page.classList.toggle("active", page.dataset.view === name));
  if (name === "memory" && !state.memory) loadMemory();
  if (name === "skills" && !state.skills.length) loadSkills();
  if (name === "mcp" && !state.mcp) loadMcp();
  if (name === "about") renderAbout();
}

/* ------------------------------ targets ------------------------------ */

function targetMode(target) {
  return target.recommended_mode === "targeted" ? "targeted" : state.mode;
}

function renderTargets() {
  const grid = $("#target-grid");
  grid.innerHTML = "";

  for (const target of state.targets) {
    const hue = TARGET_HUES[target.id] ?? 200;
    const initials = target.id.includes("-")
      ? target.id
          .split("-")
          .map((part) => part[0] ?? "")
          .join("")
          .toUpperCase()
      : target.id.slice(0, 2).toUpperCase();
    const installed = Boolean(target.installed) || target.verified;
    const absent = !target.present;
    const busy = state.busy.has(target.id);

    const card = document.createElement("article");
    card.className = `target-card${absent ? " absent" : ""}${busy ? " busy" : ""}`;
    card.style.setProperty("--hue", hue);
    card.dataset.target = target.id;

    let badge = `<span class="badge off"><span class="dot"></span>ausente</span>`;
    if (target.present && installed) {
      badge = `<span class="badge ok"><span class="dot"></span>instalado</span>`;
    } else if (target.present) {
      badge = `<span class="badge info"><span class="dot"></span>presente</span>`;
    }

    const modeLabel = targetMode(target) === "targeted" ? "direcionado" : "completo";
    const remote = target.is_remote
      ? `<span class="badge warn"><span class="dot"></span>nuvem</span>`
      : "";

    card.innerHTML = `
      <div class="tc-head">
        <div class="tc-avatar">${esc(initials)}</div>
        <div class="tc-title">
          <h3>${esc(target.label)} ${remote}</h3>
          <p title="${esc(target.detail)}">${esc(target.detail)}</p>
        </div>
        ${badge}
      </div>
      <div class="tc-meta">
        <span class="chip">prompt <b>${modeLabel}</b></span>
        ${
          target.installed
            ? `<span class="chip mono" title="${esc(target.installed)}">${esc(
                target.installed.length > 26
                  ? target.installed.slice(0, 24) + "…"
                  : target.installed
              )}</span>`
            : ""
        }
        ${
          target.verified
            ? `<span class="chip">verificado <b>✓</b></span>`
            : ""
        }
      </div>
      <p class="tc-note" data-note></p>
      <div class="tc-actions">
        <button class="btn ghost tiny" data-act="plan">Plano</button>
        <button class="btn ${installed ? "ghost" : "primary"} tiny wide" data-act="install" title="${
          installed
            ? "Reaplica o prompt; use depois de editar a memória ou atualizar a versão"
            : "Instala o prompt no cliente"
        }" ${absent && !target.is_remote ? "disabled" : ""}>${
          installed ? "Reinstalar" : "Instalar"
        }</button>
        ${
          installed || target.is_remote
            ? `<button class="btn ghost tiny" data-act="uninstall">Remover</button>`
            : ""
        }
      </div>`;

    grid.appendChild(card);

    const note = card.querySelector("[data-note]");
    if (note) {
      note.textContent =
        target.verify_note ||
        (target.verified
          ? "injeção ativa e íntegra"
          : target.installed
            ? "injeção registrada; verificação pendente"
            : "sem injeção ativa");
    }
  }
}

function setBusy(id, busy) {
  if (busy) state.busy.add(id);
  else state.busy.delete(id);
  const card = $(`.target-card[data-target="${CSS.escape(id)}"]`);
  if (card) card.classList.toggle("busy", busy);
}

async function refreshTargets() {
  if (!invoke) return;
  try {
    state.targets = await invoke("list_targets");
    renderTargets();
    $("#nav-count").textContent = state.targets.filter((t) => t.present).length;
    status("alvos atualizados");
  } catch (err) {
    toast(String(err), "err");
    log("err", String(err));
  }
}

async function installTarget(id) {
  const target = state.targets.find((t) => t.id === id);
  if (!target) return;
  const mode = targetMode(target);
  const already = Boolean(target.installed) || target.verified;

  setBusy(id, true);
  try {
    const plan = await invoke("plan_target", { target: id, op: "install", mode });
    const prompt = plan.prompt_name
      ? `Prompt: ${plan.prompt_name} (${fmt(plan.prompt_chars)} caracteres)\n\n`
      : "";
    const ok = await showModal({
      title: `${already ? "Reinstalar" : "Instalar"} em ${target.label}?`,
      desc: `${prompt}${plan.lines.join("\n")}${
        plan.notes.length ? `\n\n${plan.notes.join("\n")}` : ""
      }\n\nTudo é gravado com backup e journal.`,
      confirm: already ? "Reinstalar" : "Instalar",
    });
    if (!ok) return;
    log("dim", `plano ${id}: ${plan.lines.join(" | ")}`);

    const result = await invoke("install_target", { target: id, mode });
    const note = $(`.target-card[data-target="${CSS.escape(id)}"] [data-note]`);
    if (note) {
      note.className = "tc-note";
      note.textContent = result.verified
        ? `${already ? "Reinstalado" : "Instalado"} e verificado no cliente.`
        : result.verify_note || "Instalado; verificação manual necessária.";
    }
    log("ok", `${target.label}: ${result.op} concluído (journal ${result.journal ?? "—"})`);
    result.notes.forEach((n) => log("info", `nota: ${n}`));
    toast(`${target.label}: ${already ? "reinstalado" : "instalado"}`, "ok");
    status("instalação concluída");
    await refreshTargets();
  } catch (err) {
    const note = $(`.target-card[data-target="${CSS.escape(id)}"] [data-note]`);
    if (note) {
      note.className = "tc-note error";
      note.textContent = String(err);
    }
    log("err", `${id}: ${err}`);
    toast(String(err), "err");
  } finally {
    setBusy(id, false);
  }
}

async function uninstallTarget(id) {
  const target = state.targets.find((t) => t.id === id);
  if (!target) return;
  const remote = target.is_remote;
  const ok = await showModal({
    title: remote ? "Restaurar memória do Doubao?" : `Remover injeção de ${target.label}?`,
    desc: remote
      ? "A memória em nuvem volta ao backup local feito antes da injeção. Se o backup já era uma injeção, a memória é limpa."
      : "Os arquivos alterados voltam ao conteúdo original guardado no journal. Nada é apagado sem backup.",
    confirm: remote ? "Restaurar" : "Remover",
    danger: true,
  });
  if (!ok) return;

  setBusy(id, true);
  try {
    const command = remote ? "restore_target" : "uninstall_target";
    const result = await invoke(command, { target: id });
    log("ok", `${target.label}: ${result.op} concluído (journal ${result.journal ?? "—"})`);
    result.notes.forEach((n) => log("info", `nota: ${n}`));
    toast(`${target.label}: ${result.op}`, "ok");
    status("reversão concluída");
    await refreshTargets();
  } catch (err) {
    log("err", `${id}: ${err}`);
    toast(String(err), "err");
  } finally {
    setBusy(id, false);
  }
}

async function showPlan(id) {
  const target = state.targets.find((t) => t.id === id);
  if (!target) return;
  setBusy(id, true);
  try {
    const plan = await invoke("plan_target", { target: id, op: "install", mode: targetMode(target) });
    log("info", `plano ${id}: ${plan.lines.join(" | ")}`);
    await showModal({
      title: `Plano — ${target.label}`,
      desc: [
        plan.prompt_name ? `Prompt: ${plan.prompt_name} (${fmt(plan.prompt_chars)} caracteres)` : "",
        ...plan.lines.map((line, i) => `${i + 1}. ${line}`),
        plan.notes.length ? `\n${plan.notes.join("\n")}` : "",
      ]
        .filter(Boolean)
        .join("\n"),
      confirm: "Fechar",
    });
  } catch (err) {
    log("err", `${id}: ${err}`);
    toast(String(err), "err");
  } finally {
    setBusy(id, false);
  }
}

async function repairAll() {
  const ok = await showModal({
    title: "Reparar todas as injeções?",
    desc: "Cada alvo instalado é revertido para o estado anterior usando o journal. Útil quando outra atualização do cliente sobrescreveu o prompt.",
    confirm: "Reparar",
    danger: true,
  });
  if (!ok) return;
  try {
    status("reparando…");
    const result = await invoke("repair_targets", { target: null });
    result.lines.forEach((line) => log("info", line));
    toast("Reparação concluída", "ok");
    status("pronto");
    await refreshTargets();
  } catch (err) {
    log("err", String(err));
    toast(String(err), "err");
  }
}

/* ------------------------------ memory ------------------------------ */

async function loadMemory() {
  if (!invoke) return;
  try {
    state.memory = await invoke("memory_read");
    $("#memory-name").textContent = state.memory.name || "—";
    $("#memory-chars").textContent = `${fmt(state.memory.chars)} caracteres`;
    $("#memory-path").textContent = state.memory.path;
    $("#memory-path").title = state.memory.path;
    $("#memory-text").value = state.memory.text;
    if (!state.memory.exists) {
      log("info", "nenhum prompt encontrado; salve um para começar");
    }
  } catch (err) {
    toast(String(err), "err");
    log("err", String(err));
  }
}

async function saveMemory() {
  const text = $("#memory-text").value;
  let name = state.memory?.name || "指令集.md";
  const wanted = await showModal({
    title: "Salvar prompt",
    desc: "O arquivo é gravado em memory/ como UTF-8. Use .md e evite README.md.",
    input: true,
    value: name,
    confirm: "Salvar",
  });
  if (!wanted) return;
  try {
    const saved = await invoke("memory_write", { name: wanted, text });
    state.memory = saved;
    $("#memory-name").textContent = saved.name;
    $("#memory-chars").textContent = `${fmt(saved.chars)} caracteres`;
    $("#memory-path").textContent = saved.path;
    $("#memory-path").title = saved.path;
    log("ok", `prompt salvo: ${saved.path} (${fmt(saved.chars)} caracteres)`);
    toast("Prompt salvo", "ok");
  } catch (err) {
    log("err", String(err));
    toast(String(err), "err");
  }
}

/* ------------------------------ skills ------------------------------ */

function renderSkills() {
  const list = $("#skill-list");
  list.innerHTML = "";
  $("#skill-count").textContent = state.skills.length;

  if (!state.skills.length) {
    list.innerHTML = `<div class="skill-empty">Nenhuma skill ainda.<br />Crie uma com “Nova skill”.</div>`;
    return;
  }

  for (const skill of state.skills) {
    const item = document.createElement("button");
    item.className = `skill-item${skill.id === state.skillId ? " active" : ""}`;
    item.dataset.skill = skill.id;
    item.innerHTML = `<strong>${esc(skill.name)}</strong><span>${esc(
      skill.description || `${fmt(skill.chars)} caracteres`
    )}</span>`;
    list.appendChild(item);
  }
}

async function loadSkills() {
  if (!invoke) return;
  try {
    state.skills = await invoke("skills_list");
    if (!state.skillId && state.skills.length) state.skillId = state.skills[0].id;
    renderSkills();
    if (state.skillId) await openSkill(state.skillId);
  } catch (err) {
    toast(String(err), "err");
    log("err", String(err));
  }
}

async function openSkill(id) {
  state.skillId = id;
  renderSkills();
  try {
    const file = await invoke("skill_read", { id });
    $("#skill-id").textContent = file.id;
    $("#skill-text").value = file.text;
    $("#skill-chars").textContent = `${fmt(file.text.length)} caracteres`;
    $("#skill-path").textContent = file.path;
    $("#skill-path").title = file.path;
  } catch (err) {
    log("err", String(err));
    toast(String(err), "err");
  }
}

async function createSkill() {
  const name = await showModal({
    title: "Nova skill",
    desc: "O nome vira o diretório em skills/. Letras, números, espaço, hífen e sublinhado.",
    input: true,
    value: "",
    confirm: "Criar",
  });
  if (!name) return;
  try {
    const file = await invoke("skill_create", { name });
    log("ok", `skill criada: ${file.path}`);
    state.skills = await invoke("skills_list");
    state.skillId = file.id;
    renderSkills();
    await openSkill(file.id);
    toast("Skill criada", "ok");
  } catch (err) {
    log("err", String(err));
    toast(String(err), "err");
  }
}

async function saveSkill() {
  if (!state.skillId) {
    toast("Selecione ou crie uma skill", "warn");
    return;
  }
  try {
    const text = $("#skill-text").value;
    const file = await invoke("skill_write", { id: state.skillId, text });
    $("#skill-chars").textContent = `${fmt(text.length)} caracteres`;
    log("ok", `skill salva: ${file.path}`);
    toast("Skill salva", "ok");
    state.skills = await invoke("skills_list");
    renderSkills();
  } catch (err) {
    log("err", String(err));
    toast(String(err), "err");
  }
}

async function deleteSkill() {
  if (!state.skillId) return;
  const ok = await showModal({
    title: `Excluir “${state.skillId}”?`,
    desc: "O SKILL.md é removido com backup no journal. A pasta é apagada se ficar vazia.",
    confirm: "Excluir",
    danger: true,
  });
  if (!ok) return;
  try {
    await invoke("skill_delete", { id: state.skillId });
    log("ok", `skill removida: ${state.skillId}`);
    state.skillId = null;
    state.skills = await invoke("skills_list");
    if (state.skills.length) state.skillId = state.skills[0].id;
    renderSkills();
    $("#skill-text").value = "";
    $("#skill-id").textContent = "nenhuma skill";
    $("#skill-chars").textContent = "0 caracteres";
    $("#skill-path").textContent = "";
    if (state.skillId) await openSkill(state.skillId);
    toast("Skill excluída", "ok");
  } catch (err) {
    log("err", String(err));
    toast(String(err), "err");
  }
}

/* ------------------------------ mcp ------------------------------ */

async function loadMcp() {
  if (!invoke) return;
  try {
    state.mcp = await invoke("mcp_load");
    $("#mcp-text").value = state.mcp.text;
    $("#mcp-count").textContent = `${state.mcp.count} servidores`;
    $("#mcp-path").textContent = state.mcp.path;
    $("#mcp-path").title = state.mcp.path;
  } catch (err) {
    toast(String(err), "err");
    log("err", String(err));
  }
}

async function saveMcp() {
  try {
    const saved = await invoke("mcp_save", { text: $("#mcp-text").value });
    state.mcp = saved;
    $("#mcp-text").value = saved.text;
    $("#mcp-count").textContent = `${saved.count} servidores`;
    $("#mcp-path").textContent = saved.path;
    log("ok", `registro MCP salvo: ${saved.count} servidores`);
    toast("Registro MCP salvo", "ok");
  } catch (err) {
    log("err", String(err));
    toast(String(err), "err");
  }
}

async function applyMcp(client, label) {
  const ok = await showModal({
    title: `Aplicar MCP em ${label}?`,
    desc: "Somente servidores com enabled: true entram. O restante do arquivo do cliente é preservado e existe backup.",
    confirm: "Aplicar",
  });
  if (!ok) return;
  try {
    const message = await invoke("mcp_apply", { client });
    log("ok", message);
    toast(message, "ok");
  } catch (err) {
    log("err", String(err));
    toast(String(err), "err");
  }
}

/* ------------------------------ about ------------------------------ */

function renderAbout() {
  if (!state.env) return;
  $("#about-version").textContent = `v${state.env.version}`;
  $("#about-memory").textContent = state.env.memory_dir;
  $("#about-skills").textContent = state.env.skills_dir;
  $("#about-data").textContent = state.env.data_dir;
  $("#env-version").textContent = `v${state.env.version} · ${state.env.targets} alvos`;
}

async function openPath(kind) {
  try {
    await invoke("open_path", { kind });
  } catch (err) {
    toast(String(err), "err");
  }
}

/* ------------------------------ boot ------------------------------ */

function bindEvents() {
  $$(".nav-btn").forEach((btn) =>
    btn.addEventListener("click", () => showPage(btn.dataset.page))
  );

  $("#theme-toggle").addEventListener("click", () => {
    applyTheme(state.theme === "dark" ? "light" : "dark");
  });

  $("#console-toggle").addEventListener("click", () =>
    setConsole(!$("#console").classList.contains("open"))
  );
  $("#console-clear").addEventListener("click", () => {
    $("#console-body").innerHTML = "";
    log("dim", "console limpo");
  });
  $("#console-collapse").addEventListener("click", () => setConsole(false));

  $$("#mode-switch button").forEach((btn) =>
    btn.addEventListener("click", () => {
      state.mode = btn.dataset.mode;
      store.set("zx-mode", state.mode);
      $$("#mode-switch button").forEach((b) =>
        b.classList.toggle("active", b === btn)
      );
      $("#mode-hint").innerHTML =
        state.mode === "full"
          ? "Prompt completo de <code>memory/</code>. Use direcionado quando o cliente tiver limite de caracteres."
          : "Prompt curto de <code>memory/针对/</code>, feito para limites de 10–12 mil caracteres.";
      renderTargets();
    })
  );

  $("#btn-refresh").addEventListener("click", refreshTargets);
  $("#btn-repair").addEventListener("click", repairAll);

  $("#target-grid").addEventListener("click", (ev) => {
    const btn = ev.target.closest("[data-act]");
    if (!btn) return;
    const id = btn.closest(".target-card")?.dataset.target;
    if (!id) return;
    if (btn.dataset.act === "install") installTarget(id);
    if (btn.dataset.act === "uninstall") uninstallTarget(id);
    if (btn.dataset.act === "plan") showPlan(id);
  });

  $("#btn-memory-reload").addEventListener("click", loadMemory);
  $("#btn-memory-save").addEventListener("click", saveMemory);

  $("#btn-skill-new").addEventListener("click", createSkill);
  $("#btn-skill-save").addEventListener("click", saveSkill);
  $("#btn-skill-delete").addEventListener("click", deleteSkill);
  $("#skill-list").addEventListener("click", (ev) => {
    const item = ev.target.closest("[data-skill]");
    if (item) openSkill(item.dataset.skill);
  });

  $("#btn-mcp-reload").addEventListener("click", loadMcp);
  $("#btn-mcp-save").addEventListener("click", saveMcp);
  $$("[data-mcp-client]").forEach((btn) =>
    btn.addEventListener("click", () =>
      applyMcp(btn.dataset.mcpClient, btn.textContent.trim())
    )
  );

  $$("[data-open-url]").forEach((btn) =>
    btn.addEventListener("click", async () => {
      try {
        await invoke("open_url", { url: btn.dataset.openUrl });
      } catch (err) {
        toast(String(err), "err");
      }
    })
  );
  $$("[data-open-path]").forEach((btn) =>
    btn.addEventListener("click", () => openPath(btn.dataset.openPath))
  );

  $$("[data-win]").forEach((btn) =>
    btn.addEventListener("click", async () => {
      const action = btn.dataset.win;
      try {
        if (action === "min") await invoke("win_minimize");
        if (action === "max") await invoke("win_toggle_maximize");
        if (action === "close") await invoke("win_close");
      } catch (err) {
        log("err", String(err));
      }
    })
  );

  document.addEventListener("keydown", (ev) => {
    if (!(ev.ctrlKey || ev.metaKey) || ev.key.toLowerCase() !== "s") return;
    const page = $(".nav-btn.active")?.dataset.page;
    ev.preventDefault();
    if (page === "memory") saveMemory();
    if (page === "skills") saveSkill();
    if (page === "mcp") saveMcp();
  });

  $("#btn-skill-new").title = "Criar skill (Ctrl+N)";
  document.addEventListener("keydown", (ev) => {
    const typing = /^(INPUT|TEXTAREA)$/.test(ev.target.tagName);
    if (ev.ctrlKey && ev.key.toLowerCase() === "n" && !typing) {
      ev.preventDefault();
      createSkill();
    }
  });
}

async function boot() {
  applyTheme(state.theme);
  $("#mode-hint").innerHTML =
    state.mode === "full"
      ? "Prompt completo de <code>memory/</code>. Use direcionado quando o cliente tiver limite de caracteres."
      : "Prompt curto de <code>memory/针对/</code>, feito para limites de 10–12 mil caracteres.";
  $$("#mode-switch button").forEach((b) =>
    b.classList.toggle("active", b.dataset.mode === state.mode)
  );
  bindEvents();
  if (store.get("zx-console") === "1") setConsole(true);

  log("dim", "ZERO-X iniciado");
  if (!invoke) {
    log("err", "API Tauri não encontrada — abra pelo executável do app.");
    toast("Abra pelo executável do ZERO-X, não pelo navegador.", "err");
    $("#env-version").textContent = "modo navegador";
    return;
  }

  try {
    state.env = await invoke("env_info");
    renderAbout();
    log("info", `ambiente: ${state.env.home}`);
    log("info", `prompts: ${state.env.memory_dir}`);
    status("pronto");
  } catch (err) {
    log("err", String(err));
    toast(String(err), "err");
  }

  await refreshTargets();
}

boot();
