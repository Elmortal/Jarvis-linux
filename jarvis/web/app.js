// Интерфейс Jarvis. Без сборки: один модуль, маленький помощник h() вместо фреймворка.

const $ = (s, root = document) => root.querySelector(s);
const SVG = "http://www.w3.org/2000/svg";

function h(tag, props, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props || {})) {
    if (v === undefined || v === null || v === false) continue;
    if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k === "class") el.className = v;
    else if (k in el && !["list", "form", "style"].includes(k)) el[k] = v;
    else el.setAttribute(k, v === true ? "" : v);
  }
  for (const kid of kids.flat(3)) if (kid !== null && kid !== undefined && kid !== false) el.append(kid);
  return el;
}

function icon(name) {
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("class", "i");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS(SVG, "use");
  use.setAttribute("href", `/static/icons.svg#${name}`);
  svg.append(use);
  return svg;
}

const iconBtn = (name, label, onclick, props = {}) =>
  h("button", { class: "icon", type: "button", title: label, "aria-label": label, onclick, ...props }, icon(name));
const btn = (label, onclick, { name, cls = "", ...props } = {}) =>
  h("button", { class: `btn ${cls}`, type: "button", onclick, ...props }, name && icon(name), label);

async function api(path, { method = "GET", body } = {}) {
  let reply;
  try {
    reply = await fetch(`/api/${path}`, {
      method, headers: body === undefined ? {} : { "Content-Type": "application/json" }, body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch {
    throw new Error("Jarvis не отвечает. Возможно, он завершил работу");
  }
  const data = await reply.json().catch(() => ({}));
  if (!reply.ok) throw new Error(data.error || `Ошибка ${reply.status}`);
  return data;
}
const post = (path, body = {}) => api(path, { method: "POST", body });

function toast(text, bad = false) {
  const el = h("div", { class: `toast ${bad ? "bad" : ""}` }, text);
  $("#toasts").append(el);
  setTimeout(() => el.remove(), bad ? 7000 : 3000);
}
const fail = (e) => toast(e.message, true);
const run = (fn) => async (...args) => { try { return await fn(...args); } catch (e) { fail(e); } };

// --- состояние

let S = null; // ответ /api/boot
let view = null; // текущая страница: { on(kind, data) }
let thinking = false;
const save = run(async (patch) => { S.settings = await api("settings", { method: "PATCH", body: patch }); look(); nav(); });
const command = run((text) => post("command", { text }));

function look() {
  const a = S.settings.appearance;
  const root = document.documentElement;
  const light = a.theme === "light" || (a.theme === "auto" && matchMedia("(prefers-color-scheme: light)").matches);
  root.dataset.theme = light ? "light" : "dark";
  if (/^#[0-9a-f]{6}$/i.test(a.accent)) {
    root.style.setProperty("--accent", a.accent);
    const [r, g, b] = [1, 3, 5].map((i) => parseInt(a.accent.slice(i, i + 2), 16));
    root.style.setProperty("--on-accent", r * 0.299 + g * 0.587 + b * 0.114 > 140 ? "#1b1507" : "#fff");
  }
}

const fmt = {
  deg: (n) => `${n > 0 ? "+" : n < 0 ? "−" : ""}${Math.abs(n)}°`,
  time: (d) => d.toLocaleTimeString("ru", { hour: "2-digit", minute: "2-digit" }),
  when(iso) {
    const d = new Date(iso), days = Math.round((new Date(d).setHours(0, 0, 0, 0) - new Date().setHours(0, 0, 0, 0)) / 864e5);
    const day = days === 0 ? "сегодня" : days === 1 ? "завтра" : d.toLocaleDateString("ru", { day: "numeric", month: "long" });
    return `${day} в ${fmt.time(d)}`;
  },
  size: (n) => (n >= 1e9 ? `${(n / 1e9).toFixed(1).replace(".", ",")} ГБ` : `${Math.max(1, Math.round(n / 1e6))} МБ`),
};

// --- навигация

const PAGES = [
  ["talk", "Разговор", "message-circle"], ["commands", "Команды", "terminal"], ["scenarios", "Сценарии", "workflow"],
  ["plans", "Расписание", "calendar-clock"], ["apps", "Программы", "layout-grid"], ["phone", "Телефон", "smartphone"],
  ["settings", "Настройки", "settings"], ["check", "Проверка", "stethoscope"],
];

function micText() {
  const v = S.voice, on = S.settings.voice.enabled, name = S.settings.assistant.name;
  if (S.demo) return ["Демонстрация", "микрофон не подключён"];
  if (!on) return ["Микрофон выключен", "нажмите, чтобы включить"];
  if (v.state === "error") return ["Микрофон не работает", v.problem];
  if (thinking) return ["Выполняю", ""];
  if (v.state === "listening") return ["Слушаю", "говорите"];
  if (S.settings.voice.push_to_talk) return ["Жду кнопку", "«Говорить» или jarvis listen"];
  return ["Микрофон включён", `скажите «${name}»`];
}

function nav() {
  const [title, sub] = micText();
  const here = location.hash.slice(1).split("/")[0] || "talk";
  const on = S.settings.voice.enabled && !S.demo;
  $("#nav").replaceChildren(
    h("div", { class: "brand" }, h("img", { src: "/static/icon.svg", alt: "" }), S.settings.assistant.name),
    ...PAGES.map(([id, label, i]) => h("a", { href: `#${id}`, "aria-current": here === id ? "page" : null }, icon(i), label)),
    h("button", {
      class: "mic", type: "button", "data-state": on ? S.voice.state : "off", disabled: S.demo,
      onclick: () => save({ voice: { enabled: !S.settings.voice.enabled } }),
    }, icon(on ? "mic" : "mic-off"), h("span", {}, h("b", {}, title), h("span", { class: "small dim" }, sub))),
  );
}

function route() {
  const [id] = (location.hash.slice(1) || "talk").split("/");
  view = null;
  nav();
  const page = { talk, commands, scenarios, plans, apps, phone, settings, check, setup }[id] || talk;
  // Каждая страница рисует в своём блоке: опоздавшая не попадёт на экран
  const main = h("div", { class: "view" });
  $("#main").scrollTop = 0;
  $("#main").replaceChildren(main);
  Promise.resolve(page(main)).then((v) => { if (main.isConnected) view = v || {}; else v?.leave?.(); }).catch((e) => {
    main.replaceChildren(h("div", { class: "page" }, h("p", {}, e.message), h("p", { class: "row", style: "margin-top:14px" }, btn("Повторить", route))));
  });
}

const pageOf = (title, hint, ...rest) =>
  h("div", { class: "page" }, h("div", { class: "head" }, h("div", {}, h("h1", {}, title), hint && h("p", {}, hint)), rest.shift()), ...rest);

// --- разговор

function rich(text) {
  // Блоки кода показываем отдельно, остальное — обычным текстом
  return text.split(/```\w*\n?/).map((part, i) => (i % 2 ? h("pre", {}, part.trimEnd()) : part.replace(/\*\*(.+?)\*\*/g, "$1")));
}

function bubble(m) {
  return h("div", { class: `say ${m.role} ${m.error ? "error" : ""}`, "data-id": m.id }, rich(m.text));
}

function talk(main) {
  const log = h("div", { class: "log", "aria-live": "polite" });
  const input = h("input", { type: "text", placeholder: "Команда или вопрос", "aria-label": "Команда или вопрос", autocomplete: "off", maxLength: 2000 });
  const meter = h("canvas", { id: "meter", width: 152, height: 52, "aria-hidden": "true" });
  const heard = h("div", { class: "heard" });
  const past = S.log.filter((m) => m.role === "user").map((m) => m.text);
  let at = past.length;
  const send = () => {
    const text = input.value.trim();
    if (!text) return;
    past.push(text);
    at = past.length;
    input.value = "";
    command(text);
  };
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") send();
    else if (e.key === "ArrowUp" && at > 0) { input.value = past[--at]; e.preventDefault(); }
    else if (e.key === "ArrowDown") { at = Math.min(past.length, at + 1); input.value = past[at] || ""; }
  });
  const speak = iconBtn("mic", "Говорить", run(() => post("listen")), { class: "icon talk-btn" });
  const stop = iconBtn("square", "Остановить", run(() => post("stop")));
  const aside = h("aside", { class: "aside" });

  const paint = () => {
    log.replaceChildren(...(S.log.length ? S.log.map(bubble) : [starter()]));
    log.scrollTop = log.scrollHeight;
  };
  const starter = () => h("div", { class: "start" },
    h("h1", {}, S.settings.voice.enabled && S.voice.stt_ready ? `Скажите «${S.settings.assistant.name}, открой ютуб»` : "Напишите команду"),
    h("p", {}, "Команды можно соединять: «открой телеграм и сделай потише»."),
    h("ul", {}, [
      ["открой ютуб и сделай громкость 30", "запуск и звук"], ["напомни через 20 минут выключить духовку", "напоминания"],
      ["включи на ютубе музыку для работы", "видео и музыка"], ["сколько будет 15 процентов от 3500", "сведения"],
    ].map(([text, what]) => h("li", {}, h("button", { type: "button", onclick: () => command(text) }, text, h("span", { class: "dim small" }, what))))));

  main.append(h("div", { class: "talk" },
    h("section", { class: "dialog" },
      log,
      h("div", { class: "chips" }, S.settings.favorites.map((f) => h("button", { class: "chip", type: "button", onclick: () => command(f) }, f))),
      h("div", { class: "composer" }, input, S.demo ? null : meter, stop, iconBtn("send", "Отправить", send), S.demo ? null : speak),
      heard),
    aside));
  paint();
  const drop = widgets(aside);
  const levels = new Array(19).fill(0);
  const draw = () => {
    const c = meter.getContext("2d"), color = getComputedStyle(document.documentElement);
    c.clearRect(0, 0, 152, 52);
    c.fillStyle = color.getPropertyValue(S.voice.state === "listening" ? "--good" : "--accent");
    levels.forEach((v, i) => { const x = Math.max(4, v * 48); c.beginPath(); c.roundRect(i * 8, 26 - x / 2, 4, x, 2); c.fill(); });
  };
  draw();
  const marks = () => speak.classList.toggle("on", S.voice.state === "listening");
  marks();
  input.focus({ preventScroll: true });
  return {
    leave: drop,
    on(kind, d) {
      if (kind === "message") {
        const old = log.querySelector(`[data-id="${d.id}"]`);
        if (S.log.length <= 1) log.replaceChildren();
        old ? old.replaceWith(bubble(d)) : log.append(bubble(d));
        log.scrollTop = log.scrollHeight;
        if (d.role === "user") heard.textContent = "";
      } else if (kind === "stream") {
        let el = log.querySelector(`[data-id="${d.id}"]`);
        if (d.text === null) return el?.remove();
        if (!el) { $(".start", log)?.remove(); el = h("div", { class: "say assistant live", "data-id": d.id }); log.append(el); }
        el.replaceChildren(...rich(d.text));
        log.scrollTop = log.scrollHeight;
      } else if (kind === "card" && d.kind === "files" && d.items.length > 1) {
        log.append(h("div", { class: "say assistant found" }, d.items.map((f, i) => h("div", {}, `${i + 1}. ${f.name} `, h("span", { class: "dim" }, f.path.replace(/\/[^/]*$/, ""))))));
        log.scrollTop = log.scrollHeight;
      } else if (kind === "card" && d.kind === "disk") {
        log.append(h("div", { class: "say assistant found" }, d.items.slice(0, 8).map((f) => h("div", {}, `${fmt.size(f.bytes)} — ${f.name}`))));
      } else if (kind === "level") {
        levels.push(d.level); levels.shift(); draw();
      } else if (kind === "heard") heard.textContent = `Услышал: ${d.text}`;
      else if (kind === "voice") marks();
      else if (kind === "cleared") paint();
    },
  };
}

function widgets(root) {
  const clock = h("div", { class: "clock num" }), date = h("div", { class: "dim", style: "margin-top:6px" });
  const weather = h("div"), rates = h("div"), pc = h("div"), plans = h("div");
  root.append(h("div", {}, clock, date), weather, plans, pc, rates);
  const tick = () => {
    const now = new Date();
    clock.textContent = fmt.time(now);
    date.textContent = now.toLocaleDateString("ru", { weekday: "long", day: "numeric", month: "long" });
  };
  const bar = (title, value, text) => [h("div", { class: "kv" }, title, h("span", { class: "num dim" }, text)), h("div", { class: "bar" }, h("i", { style: `width:${value}%` }))];
  const load = async () => {
    try {
      const d = await api("info");
      pc.replaceChildren(h("h3", {}, "Компьютер"), ...bar("Процессор", d.cpu, `${d.cpu}%${d.temp ? `, ${Math.round(d.temp)}°` : ""}`),
        ...bar("Память", d.mem, `${d.mem}%`), ...bar("Диск", 100 - (d.disk_free / d.disk_total) * 100, `свободно ${fmt.size(d.disk_free)}`),
        ...(d.playing?.title ? [h("h3", { style: "margin-top:16px" }, "Играет"), h("div", {}, d.playing.title), h("div", { class: "dim small" }, d.playing.artist || "")] : []));
    } catch { pc.replaceChildren(); }
  };
  const loadPlans = async () => {
    const { items } = await api("planner");
    plans.replaceChildren(...(items.length ? [h("h3", {}, "Ближайшее"), ...items.slice(0, 3).map((i) => h("div", { style: "margin-bottom:8px" }, i.text || PLAN[i.kind], h("div", { class: "dim small" }, fmt.when(i.at))))] : []));
  };
  tick(); load(); loadPlans().catch(() => {});
  if (S.settings.general.city) api("weather").then((w) => weather.replaceChildren(h("h3", {}, w.city), h("div", {}, `${fmt.deg(w.temp)}, ${w.sky}`), h("div", { class: "dim small" }, `ощущается как ${fmt.deg(w.feels)}`))).catch(() => {});
  else weather.replaceChildren(h("a", { href: "#settings/general", class: "small" }, "Укажите город, чтобы видеть погоду"));
  api("rates").then(({ items }) => rates.replaceChildren(h("h3", {}, "Курс ЦБ"), ...items.map((r) => h("div", { class: "kv num" }, r.code, h("span", {}, r.value.toFixed(2).replace(".", ","), " ", h("span", { class: `small ${r.delta >= 0 ? "up" : "down"}` }, `${r.delta >= 0 ? "+" : "−"}${Math.abs(r.delta).toFixed(2).replace(".", ",")}`)))))).catch(() => {});
  const timers = [setInterval(tick, 5000), setInterval(load, 5000)];
  widgets.plans = () => loadPlans().catch(() => {});
  return () => timers.forEach(clearInterval);
}

// --- команды

async function commands(main) {
  const { items, problems } = await api("commands");
  const list = h("div");
  const search = h("input", { type: "search", placeholder: "Найти команду", "aria-label": "Найти команду", oninput: () => paint() });
  const page = pageOf("Команды", "Говорить можно по-разному: здесь примеры. К любой команде добавляется своя фраза.",
    h("a", { class: "btn main", href: "#scenarios" }, icon("plus"), "Своя команда"));
  if (problems.length) page.append(h("div", { class: "note" }, h("b", {}, "Не всё загрузилось"), problems.map((p) => h("div", { class: "small" }, p))));
  page.append(search, list);
  main.append(page);

  const edit = (c, row) => {
    const field = h("textarea", { rows: 3, placeholder: "по одной фразе на строку", "aria-label": "Свои фразы", value: c.extra.join("\n") });
    row.append(h("div", { style: "flex-basis:100%", class: "stack" }, field,
      h("div", { class: "small dim" }, "Понимает: ", c.phrases.slice(0, 4).map((p) => [h("code", {}, p), " "])),
      h("div", { class: "row" }, btn("Сохранить", run(async () => {
        const extra = field.value.split("\n").map((s) => s.trim()).filter(Boolean);
        await api(`commands/${c.id}`, { method: "PATCH", body: { extra } });
        c.extra = extra; paint(); toast("Фразы сохранены");
      }), { cls: "main" }), btn("Отмена", () => paint()))));
    field.focus();
  };
  const paint = () => {
    const q = search.value.toLowerCase().replaceAll("ё", "е");
    const groups = new Map();
    for (const c of items) {
      const text = `${c.title} ${c.example} ${c.phrases.join(" ")} ${c.extra.join(" ")}`.toLowerCase().replaceAll("ё", "е");
      if (q && !text.includes(q)) continue;
      groups.set(c.group, [...(groups.get(c.group) || []), c]);
    }
    const order = [...groups].sort((a, b) => (b[0] === "Мои команды") - (a[0] === "Мои команды"));
    list.replaceChildren(...(order.length ? order.map(([group, rows]) => h("section", { class: "section" }, h("h2", {}, group),
      h("div", { class: "list" }, rows.map((c) => {
        const row = h("div", { class: "item", style: "flex-wrap:wrap" },
          h("div", { class: "grow" }, h("div", {}, c.title), h("div", { class: "dim small" }, `«${c.example}»`, c.extra.length ? `, ваши: ${c.extra.join(", ")}` : "")),
          c.own ? h("a", { class: "icon", href: "#scenarios", title: "Изменить", "aria-label": "Изменить" }, icon("pencil")) : iconBtn("pencil", "Добавить свою фразу", () => { if (!$("textarea", row)) edit(c, row); }),
          h("input", {
            type: "checkbox", class: "sw", checked: c.enabled, "aria-label": `Включена: ${c.title}`,
            onchange: run(async (e) => { c.enabled = e.target.checked; await api(`commands/${c.id}`, { method: "PATCH", body: { enabled: c.enabled } }); }),
          }));
        return row;
      }))))
      : [h("p", { class: "empty" }, "Ничего не нашлось. Свою команду можно собрать в сценариях.")]));
  };
  paint();
}

// --- сценарии

async function scenarios(main) {
  const [data, cat] = await Promise.all([api("scenarios"), api("catalog")]);
  let items = data.items, current = items[0] || null, dirty = false;
  const pick = h("div", { class: "pick" }), editor = h("div");
  const names = h("datalist", { id: "targets" }, [...new Set(cat.items.map((i) => i.title))].map((t) => h("option", { value: t })));
  main.append(pageOf("Сценарии", "Одна фраза запускает несколько действий по порядку. Так же делаются свои команды.",
    btn("Новый сценарий", () => {
      if (dirty && !confirm("Изменения не сохранены. Продолжить без них?")) return;
      current = { id: "", title: "", phrases: [], steps: [{ do: "open", arg: "" }], reply: "", enabled: true };
      dirty = true; paint(); $("input", editor)?.focus();
    }, { name: "plus", cls: "main" }), h("div", { class: "split" }, pick, editor), names));

  const groups = Map.groupBy ? Map.groupBy(data.actions, (a) => a.group) : data.actions.reduce((m, a) => m.set(a.group, [...(m.get(a.group) || []), a]), new Map());
  const info = Object.fromEntries(data.actions.map((a) => [a.name, a]));

  const commit = async (list) => { ({ items } = await api("scenarios", { method: "PUT", body: { items: list } })); dirty = false; };

  const paint = () => {
    pick.replaceChildren(...items.map((s) => h("button", {
      type: "button", "aria-current": current?.id === s.id ? "true" : null,
      onclick: () => { if (dirty && !confirm("Изменения не сохранены. Продолжить без них?")) return; dirty = false; current = structuredClone(s); paint(); },
    }, s.title, h("small", {}, s.enabled ? `«${s.phrases[0]}»` : "выключен"))));
    if (!items.length) pick.append(h("p", { class: "empty" }, "Пока пусто"));
    editor.replaceChildren(current ? form(current) : h("p", { class: "empty" }, "Выберите сценарий или создайте новый."));
  };

  const form = (s) => {
    const touch = () => { dirty = true; };
    const steps = h("div", { class: "stack" });
    const paintSteps = () => steps.replaceChildren(...s.steps.map((st, i) => {
      const meta = info[st.do] || { arg: "" };
      const move = (d) => () => { [s.steps[i], s.steps[i + d]] = [s.steps[i + d], s.steps[i]]; touch(); paintSteps(); };
      return h("div", { class: "step" }, h("span", { class: "n num" }, i + 1),
        h("select", { "aria-label": "Действие", onchange: (e) => { st.do = e.target.value; st.arg = ""; touch(); paintSteps(); } },
          [...groups].map(([g, list]) => h("optgroup", { label: g }, list.map((a) => h("option", { value: a.name, selected: a.name === st.do }, a.title))))),
        meta.arg ? h("input", {
          type: "text", value: st.arg, placeholder: meta.arg, "aria-label": meta.title, list: ["open", "close", "window.focus"].includes(st.do) ? "targets" : null,
          oninput: (e) => { st.arg = e.target.value; touch(); },
        }) : h("span"),
        h("span", { class: "row", style: "gap:0;flex-wrap:nowrap" }, iconBtn("arrow-up", "Выше", move(-1), { disabled: i === 0 }), iconBtn("arrow-down", "Ниже", move(1), { disabled: i === s.steps.length - 1 }),
          iconBtn("x", "Убрать шаг", () => { s.steps.splice(i, 1); touch(); paintSteps(); })));
    }));
    paintSteps();
    return h("div", { class: "stack", style: "gap:18px" },
      h("label", { class: "field" }, h("span", {}, "Название"), h("input", { type: "text", value: s.title, placeholder: "Например, вечерний режим", oninput: (e) => { s.title = e.target.value; touch(); } })),
      h("label", { class: "field" }, h("span", {}, "Фразы"), h("textarea", {
        rows: 2, value: s.phrases.join("\n"), placeholder: "по одной на строку: вечерний режим", oninput: (e) => { s.phrases = e.target.value.split("\n").map((x) => x.trim()).filter(Boolean); touch(); },
      }), h("span", { class: "dim small", style: "font-weight:400" }, "Для своего текста используйте ", h("code", {}, "{text}"), ": «запиши в журнал {text}», и вставьте {text} в шаг.")),
      h("div", { class: "field" }, h("span", {}, "Шаги"), steps, h("div", {}, btn("Добавить шаг", () => { s.steps.push({ do: "open", arg: "" }); touch(); paintSteps(); }, { name: "plus" }))),
      h("label", { class: "field" }, h("span", {}, "Ответ голосом"), h("input", { type: "text", value: s.reply || "", placeholder: "необязательно; {address} — обращение к вам", oninput: (e) => { s.reply = e.target.value; touch(); } })),
      h("label", { class: "row" }, h("input", { type: "checkbox", class: "sw", checked: s.enabled, onchange: (e) => { s.enabled = e.target.checked; touch(); } }), "Включён"),
      h("div", { class: "row" },
        btn("Сохранить", run(async () => {
          const isNew = !s.id;
          await commit(isNew ? [...items, s] : items.map((x) => (x.id === s.id ? s : x)));
          current = structuredClone(isNew ? items.at(-1) : items.find((x) => x.id === s.id));
          paint(); toast("Сценарий сохранён");
        }), { cls: "main" }),
        btn("Проверить", run(() => post("scenarios/test", { steps: s.steps, reply: s.reply })), { name: "play" }),
        s.id && btn("Удалить", run(async () => {
          if (!confirm(`Удалить «${s.title}»?`)) return;
          await commit(items.filter((x) => x.id !== s.id));
          current = items[0] ? structuredClone(items[0]) : null; paint();
        }), { name: "trash-2", cls: "bad" })));
  };
  if (current) current = structuredClone(current);
  paint();
}

// --- расписание и заметки

const PLAN = { reminder: "Напоминание", alarm: "Будильник", command: "Команда", timer: "Таймер" };
const REPEAT = { "": "один раз", daily: "каждый день", weekdays: "по будням", weekends: "по выходным", weekly: "раз в неделю" };

async function plans(main) {
  const soon = new Date(Date.now() + 36e5 - new Date().getTimezoneOffset() * 6e4).toISOString().slice(0, 16);
  const kind = h("select", { "aria-label": "Что сделать", onchange: () => { text.placeholder = kind.value === "command" ? "например: включи музыку" : "о чём напомнить"; text.hidden = kind.value === "alarm"; } },
    h("option", { value: "reminder" }, "Напомнить"), h("option", { value: "command" }, "Выполнить команду"), h("option", { value: "alarm" }, "Разбудить"));
  const text = h("input", { type: "text", placeholder: "о чём напомнить", "aria-label": "Текст" });
  const at = h("input", { type: "datetime-local", value: soon, "aria-label": "Когда" });
  const repeat = h("select", { "aria-label": "Повтор" }, Object.entries(REPEAT).map(([v, t]) => h("option", { value: v }, t)));
  const list = h("div", { class: "list" }), notes = h("div", { class: "stack" });
  const note = h("textarea", { rows: 2, placeholder: "Новая заметка", "aria-label": "Новая заметка" });
  const add = run(async () => {
    await post("planner", { kind: kind.value, text: text.value, at: at.value, repeat: repeat.value });
    text.value = "";
  });
  main.append(pageOf("Расписание", "Голосом: «напомни завтра в девять позвонить маме», «таймер на 10 минут».", null,
    h("div", { class: "card stack" },
      h("div", { style: "display:grid;grid-template-columns:repeat(auto-fit,minmax(200px,1fr));gap:10px" }, kind, text, at, repeat),
      h("div", {}, btn("Добавить", add, { cls: "main", name: "plus" }))),
    h("section", { class: "section" }, h("h2", {}, "Запланировано"), list),
    h("section", { class: "section" }, h("h2", {}, "Заметки"),
      h("div", { class: "stack" }, note, h("div", {}, btn("Записать", run(async () => { await post("notes", { text: note.value }); note.value = ""; }))), notes))));
  const load = async () => {
    const d = await api("planner");
    list.replaceChildren(...(d.items.length ? d.items.map((i) => h("div", { class: "item" }, h("span", { class: "dim" }, icon({ reminder: "bell", alarm: "alarm-clock", command: "terminal", timer: "timer" }[i.kind])),
      h("div", { class: "grow" }, i.text || PLAN[i.kind], h("div", { class: "dim small" }, fmt.when(i.at), i.repeat ? `, ${REPEAT[i.repeat]}` : "")),
      iconBtn("trash-2", "Удалить", run(() => api(`planner/${i.id}`, { method: "DELETE" }))))) : [h("p", { class: "empty" }, "Ничего не запланировано.")]));
    if (notes.contains(document.activeElement)) return;
    notes.replaceChildren(...d.notes.map((n) => h("div", { class: "card item", style: "align-items:flex-start" },
      h("textarea", { class: "grow", rows: Math.min(8, n.text.split("\n").length + Math.floor(n.text.length / 90)), value: n.text, "aria-label": "Заметка", onchange: run((e) => api(`notes/${n.id}`, { method: "PATCH", body: { text: e.target.value } })) }),
      iconBtn("copy", "Скопировать", () => navigator.clipboard.writeText(n.text).then(() => toast("Скопировано"))),
      iconBtn("trash-2", "Удалить", run(() => api(`notes/${n.id}`, { method: "DELETE" }))))));
  };
  await load();
  return { on: (k) => { if (k === "planner") load().catch(fail); } };
}

// --- программы, игры, снимки

const KIND = { app: ["Программы", "app-window"], game: ["Игры", "gamepad-2"], site: ["Сайты", "globe"], folder: ["Папки", "folder"], shot: ["Снимки экрана", "image"] };

async function apps(main) {
  let d = await api("catalog"), tab = "app";
  const search = h("input", { type: "search", placeholder: "Найти", "aria-label": "Найти", oninput: () => paint() });
  const tabs = h("div", { class: "chips", style: "margin:14px 0" }), body = h("div");
  main.append(pageOf("Программы", "Всё, что можно открыть голосом. Добавьте своё название, если ассистент не понимает стандартное.",
    btn("Обновить список", run(async () => { d = await api("catalog?scan=1"); paint(); toast("Список обновлён"); }), { name: "refresh-cw" }), search, tabs, body));
  const rename = (i, tile) => {
    const input = h("input", { type: "text", value: (d.aliases[i.id] || []).join(", "), placeholder: "свои названия через запятую", "aria-label": `Свои названия: ${i.title}` });
    const done = run(async () => {
      const words = input.value.toLowerCase().split(",").map((s) => s.trim()).filter(Boolean);
      d.aliases = { ...d.aliases, [i.id]: words };
      if (!words.length) delete d.aliases[i.id];
      await save({ app_aliases: d.aliases });
      paint();
    });
    input.addEventListener("keydown", (e) => { if (e.key === "Enter") done(); if (e.key === "Escape") paint(); });
    tile.replaceChildren(input, iconBtn("check", "Сохранить", done));
    input.focus();
  };
  const paint = async () => {
    tabs.replaceChildren(...Object.entries(KIND).map(([k, [t]]) => h("button", { class: "chip", type: "button", "aria-pressed": String(k === tab), onclick: () => { tab = k; paint(); } }, t)));
    if (tab === "shot") {
      const s = await api("shots");
      body.replaceChildren(s.items.length ? h("div", { class: "shots" }, s.items.map((x) => h("a", { href: `/api/shots/${encodeURIComponent(x.name)}`, target: "_blank" }, h("img", { src: `/api/shots/${encodeURIComponent(x.name)}`, loading: "lazy", alt: x.name }), new Date(x.at * 1000).toLocaleString("ru", { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" }))))
        : h("p", { class: "empty" }, `Снимков пока нет. Скажите «сделай скриншот» — он сохранится в ${s.folder}.`));
      return;
    }
    const q = search.value.toLowerCase();
    const rows = d.items.filter((i) => i.kind === tab && (!q || `${i.title} ${i.names.join(" ")} ${(d.aliases[i.id] || []).join(" ")}`.toLowerCase().includes(q))).sort((a, b) => a.title.localeCompare(b.title, "ru"));
    body.replaceChildren(rows.length ? h("div", { class: "grid" }, rows.map((i) => {
      const ph = () => h("span", { class: "ph" }, icon(KIND[i.kind][1]));
      const img = i.icon ? h("img", { src: `/api/icon?name=${encodeURIComponent(i.icon)}`, alt: "", loading: "lazy", onerror: (e) => e.target.replaceWith(ph()) }) : ph();
      const said = d.aliases[i.id]?.[0] || i.names.find((n) => /[а-яё]/i.test(n) && n !== i.title);
      const tile = h("div", { class: "tile" }, img, h("div", { class: "grow" }, h("b", { title: i.title }, i.title), h("span", { class: "dim small" }, said ? `«${said}»` : "")),
        iconBtn("pencil", `Своё название: ${i.title}`, () => rename(i, tile)), iconBtn("play", `Открыть: ${i.title}`, run(() => post("catalog/open", { id: `${i.kind}:${i.id}` }))));
      return tile;
    })) : h("p", { class: "empty" }, tab === "game" ? "Игр не нашлось. Поддерживаются Steam, Lutris и игры из меню программ." : "Ничего не нашлось."));
  };
  paint();
}

// --- телефон

async function phone(main) {
  const d = await api("remote");
  const toggle = h("input", { type: "checkbox", class: "sw", checked: d.enabled, "aria-label": "Доступ с телефона", onchange: async (e) => { await save({ remote: { enabled: e.target.checked } }); setTimeout(route, 700); } });
  main.append(pageOf("Телефон", "Управление с телефона через браузер, без установки. Оба устройства должны быть в одной домашней сети.", null,
    h("div", { class: "list" }, h("label", { class: "set" }, h("div", {}, "Доступ с телефона", h("div", { class: "hint" }, "Открывает порт в локальной сети. С телефона доступны только команды: настройки и ключи не видны.")), toggle)),
    d.enabled && h("section", { class: "section" }, h("div", { class: "row", style: "gap:28px;align-items:flex-start" },
      h("div", { class: "qr", innerHTML: d.qr }),
      h("div", { class: "stack", style: "max-width:380px" }, h("p", {}, "Наведите камеру телефона на код. Ссылка работает как ключ, никому её не пересылайте."), h("code", {}, d.url.replace(/\?t=.*/, "")),
        d.firewall ? h("div", { class: "note stack" }, h("div", {}, "В системе включён межсетевой экран ufw. Если страница на телефоне не открывается, выполните в терминале:"),
          h("div", { class: "row", style: "flex-wrap:nowrap" }, h("code", { class: "grow" }, d.firewall), iconBtn("copy", "Скопировать команду", () => navigator.clipboard.writeText(d.firewall).then(() => toast("Скопировано")))))
          : h("p", { class: "dim small" }, `Если страница не открывается, разрешите в брандмауэре порт ${new URL(d.url).port}.`),
        h("div", {}, btn("Отозвать доступ", run(async () => { await post("remote/reset"); toast("Старая ссылка больше не работает"); route(); }), { cls: "bad" })))))));
}

// --- настройки

const val = (path) => path.split(".").reduce((o, k) => o?.[k], S.settings);
const patchOf = (path, v) => path.split(".").reduceRight((acc, k) => ({ [k]: acc }), v);
const put = (path) => (v) => save(patchOf(path, v));

const set = (title, hint, control, wide) => h(control?.matches?.("input,select,textarea") ? "label" : "div", { class: `set ${wide ? "wide" : ""}` }, h("div", {}, title, hint && h("div", { class: "hint" }, hint)), control);
const sw = (path) => h("input", { type: "checkbox", class: "sw", checked: val(path), onchange: (e) => put(path)(e.target.checked) });
const txt = (path, props = {}) => h("input", { type: "text", value: val(path) ?? "", onchange: (e) => put(path)(e.target.value.trim()), ...props });
const sel = (path, options, after) => h("select", { onchange: async (e) => { await put(path)(e.target.value); after?.(); } }, Object.entries(options).map(([v, t]) => h("option", { value: v, selected: v === val(path) }, t)));
const range = (path, min, max, step) => h("input", { type: "range", min, max, step, value: val(path), onchange: (e) => put(path)(+e.target.value) });

function modelList(kind, items, repaint) {
  const path = kind === "stt" ? "voice.stt" : "voice.tts";
  return h("div", { class: "stack", role: "radiogroup" }, items.filter((m) => m.kind === kind).map((m) => {
    const state = m.progress !== null && m.progress !== undefined ? h("span", { class: "dim num", "data-dl": m.id }, `${m.progress}%`)
      : m.installed ? (kind === "tts" ? btn("Послушать", run(async () => { await save({ voice: { tts: m.id } }); repaint(); await post("voice/preview"); }), { name: "volume-2" }) : null)
      : btn(`Скачать, ${Math.round(m.bytes / 1e6)} МБ`, run(async () => { await post(`models/${m.id}`); if (kind === "stt") await post("models/silero-vad"); repaint(); }), { name: "download" });
    return h("div", { class: "model" }, h("input", { type: "radio", name: kind, id: `m-${m.id}`, checked: val(path) === m.id, disabled: !m.installed, onchange: () => put(path)(m.id) }),
      h("label", { for: `m-${m.id}`, class: "grow", style: "flex:1" }, m.title, h("div", { class: "hint dim small" }, m.note)), state);
  }));
}

function trainer() {
  const box = h("div", { class: "stack" });
  let got = null;
  const paint = () => box.replaceChildren(...(got ? [
    h("div", {}, `Скажите «${S.settings.assistant.name}» пять раз с паузами. Услышано: ${got.length} из 5`),
    h("div", { class: "chips" }, got.map((g) => h("span", { class: "chip" }, g))),
    h("div", { class: "row" }, btn("Готово", () => finish(), { cls: "main" }), btn("Отмена", () => { got = null; post("voice/training", { on: false }).catch(() => {}); paint(); }))]
    : [h("div", { class: "row" }, btn("Начать", run(async () => { await post("voice/training", { on: true }); got = []; paint(); }), { name: "mic" }),
      S.settings.assistant.heard_as.length ? h("span", { class: "small dim" }, `Запомнено: ${S.settings.assistant.heard_as.join(", ")} `, h("button", { class: "chip", type: "button", onclick: async () => { await save({ assistant: { heard_as: [] } }); paint(); } }, "забыть")) : null)]));
  const finish = run(async () => {
    const words = got.map((g) => g.toLowerCase().replaceAll("ё", "е").replace(/[^a-zа-я ]/g, "").trim()).filter((w) => w.length > 3 && w.split(" ").length < 3).map((w) => w.replace(" ", ""));
    got = null;
    await post("voice/training", { on: false });
    await save({ assistant: { heard_as: [...new Set([...S.settings.assistant.heard_as, ...words])].slice(0, 20) } });
    paint(); toast("Запомнил, как вы произносите имя");
  });
  trainer.on = (d) => { if (got && d.training) { got.push(d.text); got.length >= 5 ? finish() : paint(); } };
  paint();
  return box;
}

async function settings(main) {
  const s = S.settings;
  const [mods, devs] = await Promise.all([api("models"), api("devices").catch(() => ({ items: [] }))]);
  const voices = h("div"), stt = h("div");
  const repaint = async () => { const m = await api("models"); voices.replaceChildren(modelList("tts", m.items, repaint)); stt.replaceChildren(modelList("stt", m.items, repaint)); };
  voices.append(modelList("tts", mods.items, repaint));
  stt.append(modelList("stt", mods.items, repaint));

  const sections = {
    general: ["Основное", [
      set("Имя ассистента", "Показывается в окне и в ответах.", txt("assistant.name")),
      set("На что откликается", "Через запятую. Короткие слова будут срабатывать случайно.", h("input", { type: "text", value: s.assistant.wake_words.join(", "), onchange: (e) => save({ assistant: { wake_words: e.target.value.toLowerCase().split(",").map((x) => x.trim()).filter(Boolean) } }) })),
      set("Как обращаться к вам", null, txt("assistant.address")),
      set("Город", "Для погоды.", txt("general.city", { placeholder: "Москва" })),
      set("Поиск", null, sel("general.search", { yandex: "Яндекс", google: "Google", duckduckgo: "DuckDuckGo" })),
      set("Музыка", "Откроется по «включи музыку», если проигрыватель не запущен.", txt("general.music_url", { type: "url" })),
      set("Папка для снимков экрана", "Пусто — стандартная папка изображений.", txt("general.screenshots_dir", { placeholder: "~/Pictures" })),
      set("Быстрые команды", "Кнопки над строкой ввода, по одной на строку.", h("textarea", { rows: 4, value: s.favorites.join("\n"), onchange: (e) => save({ favorites: e.target.value.split("\n").map((x) => x.trim()).filter(Boolean) }) })),
      set("Запускать вместе с сеансом", null, sw("general.autostart")),
      set("Переспрашивать перед опасным", "Выключение, перезагрузка, очистка корзины, начало стрима.", sw("general.confirm_power")),
    ]],
    voice: ["Голос и микрофон", [
      set("Микрофон", "Звук обрабатывается на этом компьютере и никуда не отправляется.", sw("voice.enabled")),
      set("Только по кнопке", "Микрофон включается кнопкой «Говорить» или командой jarvis listen.", sw("voice.push_to_talk")),
      set("Устройство", null, h("select", { onchange: (e) => put("voice.input_device")(e.target.value) }, h("option", { value: "" }, "По умолчанию"), devs.items.map((d) => h("option", { value: d.id, selected: d.id === s.voice.input_device }, d.title)))),
      set("Чувствительность", "Меньше, если реагирует на шум. Больше, если не слышит.", range("voice.sensitivity", 0, 1, 0.05)),
      set("Распознавание", null, stt, true),
      set("Подстроить под мой голос", "Ассистент запомнит, как распознаётся его имя именно у вас. Помогает, если он откликается через раз.", trainer(), true),
      set("Голос ответов", null, voices, true),
      set("Скорость речи", null, range("voice.speed", 0.7, 1.6, 0.05)),
      set("Громкость речи", null, range("voice.volume", 0.2, 1, 0.05)),
      set("Что озвучивать", null, sel("assistant.replies", { all: "все ответы", answers: "только полезное", off: "ничего" })),
      set("Ждать продолжения", "Сколько секунд после ответа принимать команду без имени. 0 — не ждать.", h("input", { type: "number", min: 0, max: 30, value: s.assistant.follow_up_seconds, onchange: (e) => put("assistant.follow_up_seconds")(+e.target.value) })),
      set("Звуковые сигналы", null, sw("voice.chime")),
      set("Двойной хлопок", "Команда, которую он выполнит. Пусто — выключено.", txt("voice.clap", { placeholder: "например: включи музыку" })),
    ]],
    ai: ["ИИ", aiSection()],
    contacts: ["Контакты", [set("Кому писать в Telegram", "«Напиши Пете скоро буду» откроет чат с готовым текстом. Отправит его слово «отправь».", contacts(), true)]],
    obs: ["OBS", [
      set("Адрес", "В OBS: Сервис → Настройки сервера WebSocket → включить.", txt("obs.host")),
      set("Порт", null, h("input", { type: "number", value: s.obs.port, onchange: (e) => put("obs.port")(+e.target.value) })),
      set("Пароль", null, h("input", { type: "password", placeholder: s.obs.password ? "сохранён" : "", autocomplete: "off", onchange: (e) => put("obs.password")(e.target.value) })),
    ]],
    look: ["Вид", [
      set("Тема", null, sel("appearance.theme", { dark: "тёмная", light: "светлая", auto: "как в системе" })),
      set("Цвет", null, h("input", { type: "color", value: s.appearance.accent, onchange: (e) => put("appearance.accent")(e.target.value) })),
    ]],
    copy: ["Перенос и выход", [
      set("Резервная копия", "Настройки, сценарии, заметки и расписание. Ключи и пароли в файл не попадают.", h("div", { class: "row" }, h("a", { class: "btn", href: "/api/export", download: "" }, icon("download"), "Сохранить"),
        h("label", { class: "btn" }, icon("upload"), "Загрузить", h("input", { type: "file", accept: ".json", hidden: true, onchange: run(async (e) => {
          const file = e.target.files[0];
          if (!file || !confirm("Текущие настройки и сценарии будут заменены. Продолжить?")) return;
          await post("import", JSON.parse(await file.text()));
          await boot(); toast("Настройки загружены");
        }) }))), true),
      set("Очистить разговор", "Убирает историю с экрана и из памяти ИИ.", btn("Очистить", run(async () => { await post("ai/clear"); S.log = []; toast("Очищено"); }))),
      set("Завершить работу", "Ассистент перестанет слушать до следующего запуска.", btn("Выключить Jarvis", run(async () => { await post("quit"); document.body.replaceChildren(h("div", { class: "page" }, h("h1", {}, "Jarvis выключен"), h("p", { class: "dim" }, "Запустить снова можно из меню программ."))); }), { name: "power", cls: "bad" })),
    ]],
  };
  main.append(pageOf("Настройки", null, null,
    h("div", { class: "jump" }, Object.entries(sections).map(([id, [t]]) => h("a", { href: `#settings/${id}`, onclick: (e) => { e.preventDefault(); $(`#s-${id}`).scrollIntoView({ block: "start" }); } }, t))),
    Object.entries(sections).map(([id, [t, rows]]) => h("section", { class: "section", id: `s-${id}`, style: "scroll-margin-top:16px" }, h("h2", {}, t), rows instanceof Node ? rows : h("div", { class: "list" }, rows)))));
  const target = location.hash.split("/")[1];
  if (target) $(`#s-${target}`)?.scrollIntoView({ block: "start" });
  return {
    on(kind, d) {
      if (kind === "heard") trainer.on?.(d);
      if (kind !== "download") return;
      if (d.error) toast(d.error, true);
      const el = $(`[data-dl="${d.id}"]`);
      if (d.percent === null) repaint().catch(fail);
      else if (el) el.textContent = `${d.percent}%`;
    },
  };
}

function aiSection() {
  const box = h("div", { class: "list" });
  const paint = () => {
    const a = S.settings.ai, p = S.providers[a.provider];
    const model = h("select", { "aria-label": "Модель", onchange: (e) => put("ai.model")(e.target.value) }, h("option", { value: a.model }, a.model || (p.key ? "нажмите «Список»" : "первая доступная")));
    const load = btn("Список", run(async () => {
      const { items } = await api("ai/models");
      model.replaceChildren(...(items.length ? items : [""]).map((m) => h("option", { value: m, selected: m === a.model }, m || "моделей нет")));
      if (items.length && !items.includes(a.model)) await put("ai.model")(items[0]);
      toast(`Доступно моделей: ${items.length}`);
    }), { name: "refresh-cw" });
    const local = ["ollama", "custom"].includes(a.provider);
    box.replaceChildren(...[
      set("Отвечать на вопросы через ИИ", "Включается, когда фраза не похожа на команду.", sw("ai.enabled")),
      set("Сервис", null, sel("ai.provider", Object.fromEntries(Object.entries(S.providers).map(([k, v]) => [k, v.title])), async () => { await save({ ai: { model: "" } }); paint(); })),
      p.key || a.provider === "custom" ? set("Ключ", p.site ? h("span", {}, "Хранится только на этом компьютере. ", h("a", { href: p.site, target: "_blank", rel: "noreferrer" }, "Получить ключ")) : "Если сервер его требует.",
        h("input", { type: "password", autocomplete: "off", placeholder: a.keys[a.provider] ? "сохранён" : "вставьте ключ", onchange: async (e) => { await save({ ai: { keys: { [a.provider]: e.target.value.trim() } } }); paint(); } })) : null,
      local ? set("Адрес сервера", a.provider === "ollama" ? h("span", {}, "Пусто — этот компьютер. ", h("a", { href: p.site, target: "_blank", rel: "noreferrer" }, "Скачать Ollama")) : "Например, http://127.0.0.1:1234/v1",
        txt("ai.base_url", { placeholder: a.provider === "ollama" ? "http://127.0.0.1:11434/v1" : "http://…/v1" })) : null,
      set("Модель", null, h("div", { class: "row", style: "flex-wrap:nowrap" }, model, load)),
      set("Роль", null, sel("ai.role", S.roles, paint)),
      set("Свои указания для роли", "Пусто — стандартные.", h("textarea", { rows: 3, value: a.roles[a.role] || "", onchange: (e) => { const roles = { ...a.roles, [a.role]: e.target.value.trim() }; if (!roles[a.role]) delete roles[a.role]; save({ ai: { roles } }); } })),
      set("Разрешить выполнять команды", "ИИ сможет сам открывать программы, ставить таймеры и менять громкость. Опасные команды всё равно переспросят.", sw("ai.allow_commands")),
    ].filter(Boolean));
  };
  paint();
  return box;
}

function contacts() {
  const box = h("div", { class: "stack" });
  const name = h("input", { type: "text", placeholder: "Имя: Петя", "aria-label": "Имя" }), tg = h("input", { type: "text", placeholder: "ник или +79…", "aria-label": "Ник или телефон" });
  const paint = () => box.replaceChildren(...S.settings.contacts.map((c, i) => h("div", { class: "item" }, h("div", { class: "grow" }, c.name, " ", h("span", { class: "dim" }, c.telegram)),
    iconBtn("trash-2", `Удалить: ${c.name}`, async () => { await save({ contacts: S.settings.contacts.filter((_, j) => j !== i) }); paint(); }))),
    h("div", { class: "row", style: "flex-wrap:nowrap" }, name, tg, btn("Добавить", async () => {
      if (!name.value.trim() || !tg.value.trim()) return toast("Впишите имя и ник", true);
      await save({ contacts: [...S.settings.contacts, { name: name.value.trim(), telegram: tg.value.trim() }] });
      name.value = tg.value = ""; paint();
    })));
  paint();
  return box;
}

// --- проверка

async function check(main) {
  const page = pageOf("Проверка", "Что работает на этом компьютере и как починить остальное.", btn("Проверить снова", route, { name: "refresh-cw" }));
  main.append(page);
  const d = await api("doctor");
  page.append(h("p", { class: "dim", style: "margin-bottom:14px" }, `${S.distro}. ${d.session}. Jarvis ${S.version}`),
    h("div", { class: "list" }, d.items.map((c) => h("div", { class: "item", style: "align-items:flex-start" },
      h("span", { style: `color:var(--${c.ok ? "good" : c.need ? "bad" : "dim"});margin-top:2px` }, icon(c.ok ? "circle-check" : c.need ? "circle-x" : "triangle-alert")),
      h("div", { class: "grow" }, c.title, h("div", { class: "dim small" }, c.detail), c.fix && h("div", { style: "margin-top:6px" }, h("code", {}, c.fix))),
      c.fix && iconBtn("copy", "Скопировать команду", () => navigator.clipboard.writeText(c.fix).then(() => toast("Скопировано")))))),
    h("section", { class: "section" }, h("h2", {}, "Кнопка «Говорить» на клавиатуре"), h("p", { class: "dim", style: "margin-bottom:8px" }, "Назначьте сочетание клавиш в настройках окружения:"), h("code", {}, d.listen_hint)),
    d.autostart_hint && h("section", { class: "section" }, h("h2", {}, "Автозапуск"), h("p", { class: "dim", style: "margin-bottom:8px" }, "Ваше окружение не читает общий автозапуск. Добавьте строку:"), h("code", {}, d.autostart_hint)));
}

// --- первый запуск

async function setup(main) {
  const { items } = await api("models");
  const missing = () => ["silero-vad", chosen.stt, chosen.tts].filter((id) => !items.find((m) => m.id === id)?.installed);
  const chosen = { stt: S.settings.voice.stt, tts: S.settings.voice.tts };
  const page = pageOf("Подготовка", missing().length ? "Осталось скачать модели. После этого голосовые команды работают без интернета." : "Всё уже скачано. Проверьте голос и город.", btn("Пропустить", async () => { await save({ setup_done: true }); location.hash = "talk"; }));
  main.append(page);
  const progress = h("div", { class: "dim num" });
  const choice = (kind) => h("div", { class: "stack" }, items.filter((m) => m.kind === kind).map((m) => h("label", { class: "model" },
    h("input", { type: "radio", name: `s-${kind}`, checked: chosen[kind] === m.id, onchange: () => { chosen[kind] = m.id; label(); } }), h("span", {}, m.title, h("span", { class: "dim small", style: "display:block" }, m.note)))));
  const waiting = new Set();
  const go = btn("Скачать и начать", run(async () => {
    go.disabled = true;
    await save({ voice: chosen });
    const need = missing();
    need.forEach((id) => waiting.add(id));
    try { for (const id of need) await post(`models/${id}`); } catch (e) { waiting.clear(); go.disabled = false; throw e; }
    if (!need.length) done();
  }), { cls: "main" });
  const label = () => { go.textContent = missing().length ? "Скачать и начать" : "Начать"; };
  label();
  const done = async () => { await save({ setup_done: true }); toast(`Готово. Скажите «${S.settings.assistant.name}»`); location.hash = "talk"; };
  page.append(h("div", { class: "list" },
    set("Распознавание речи", null, choice("stt"), true), set("Голос ответов", null, choice("tts"), true),
    set("Город", "Для погоды, можно указать позже.", txt("general.city", { placeholder: "Москва" })),
    set("Как обращаться к вам", null, txt("assistant.address"))), h("div", { class: "row", style: "margin-top:18px" }, go, progress));
  return {
    on(kind, d) {
      if (kind !== "download") return;
      if (d.error) { toast(d.error, true); go.disabled = false; waiting.clear(); progress.textContent = ""; return; }
      if (d.percent === null) { waiting.delete(d.id); if (!waiting.size && go.disabled) done(); }
      else progress.textContent = `${items.find((m) => m.id === d.id).title}: ${d.percent}%`;
    },
  };
}

// --- события

function connect() {
  const ws = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws`);
  ws.onmessage = ({ data }) => {
    const d = JSON.parse(data), kind = d.event;
    if (kind === "message") S.log = [...S.log.filter((m) => m.id !== d.id), d].slice(-300);
    else if (kind === "state") { thinking = d.state === "thinking"; nav(); }
    else if (kind === "voice") { S.voice = d; nav(); }
    else if (kind === "settings") api("boot").then((b) => { S.settings = b.settings; look(); nav(); }).catch(() => {});
    else if (kind === "planner") widgets.plans?.();
    view?.on?.(kind, d);
  };
  ws.onclose = () => setTimeout(() => boot().catch(() => ws.onclose()), 1500);
}

async function boot() {
  S = await api("boot");
  look();
  connect();
  if (!S.settings.setup_done && !location.hash) location.hash = "setup";
  route();
}

addEventListener("hashchange", () => { view?.leave?.(); route(); });
matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => S && look());
boot().catch((e) => $("#main").replaceChildren(h("div", { class: "page" }, h("h1", {}, "Нет связи с Jarvis"), h("p", { class: "dim" }, e.message))));
