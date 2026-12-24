// Подключения: свои ключи ИИ, умный дом, OBS, прокси. Здесь же страница устройств и память ассистента.

import { $, S, adopt, api, away, btn, busy, h, icon, iconBtn, nothing, pageOf, plural, post, put, run, save, secret, section, sel, set, sw, toast, txt } from "./ui.js";

const service = (id) => S.providers.find((p) => p.id === id) || S.providers[0];
const saved = (id) => S.settings.ai.keys[id] === true;
// Ключ GigaChat — два UUID через двоеточие в base64, у остальных сервисов своё начало
const giga = (key) => { try { return /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}:/i.test(atob(key.trim())); } catch { return false; } };
const guess = (key) => giga(key) ? service("gigachat") : S.providers.filter((p) => p.prefix && key.trim().startsWith(p.prefix)).sort((a, b) => b.prefix.length - a.prefix.length)[0];

/** Свой ключ или свой сервер. `done` вызывается после удачного подключения. */
export function keyForm(done, start = "") {
  let chosen = start; // пусто — узнать по ключу
  const box = h("form", { class: "key-form" });
  const pick = h("select", { "aria-label": "Сервис", onchange: () => { chosen = pick.value; paint(); } },
    h("option", { value: "" }, "Определить по ключу"), S.providers.map((p) => h("option", { value: p.id }, p.title)));
  const key = secret({ placeholder: "Вставьте ключ", "aria-label": "Ключ доступа", oninput: () => hint() });
  const url = h("input", { type: "text", "aria-label": "Адрес сервера", spellcheck: false });
  const note = h("div", { class: "hint" });
  const go = h("button", { class: "btn main", type: "submit" }, "Подключить");
  const hint = () => {
    const p = chosen ? service(chosen) : guess(key.input.value);
    note.replaceChildren(...(p ? [h("b", {}, p.title), `. ${p.note}. `, p.site && away(p.site, p.key ? "Получить ключ" : "Скачать")]
      : [key.input.value.trim() ? "Сервис по этому ключу не узнать: выберите его в списке." : "Сервис определится сам. Ключ хранится только на этом компьютере и уходит только в выбранный сервис."]));
  };
  const paint = () => {
    const p = chosen && service(chosen), own = p && !p.key;
    pick.value = chosen;
    key.input.placeholder = own ? "Ключ, если сервер его требует" : saved(chosen) ? "Ключ сохранён, можно вставить другой" : "Вставьте ключ";
    url.placeholder = chosen === "ollama" ? "Адрес, если Ollama на другом компьютере" : "http://127.0.0.1:1234/v1";
    box.replaceChildren(h("div", { class: "key-line" }, own ? (chosen === "ollama" ? url : [url, key]) : key, pick, go), note);
    hint();
  };
  box.addEventListener("submit", run(async (e) => {
    e.preventDefault();
    go.disabled = true; go.classList.add("wait");
    try {
      const got = await post("ai/key", { key: key.input.value.trim(), provider: chosen, url: url.value.trim() });
      key.input.value = "";
      adopt(got.settings);
      toast(S.demo ? "Показ: ключ не проверяется и не сохраняется" : `${got.title} подключён`);
      done(got);
    } finally { go.disabled = false; go.classList.remove("wait"); }
  }));
  paint();
  return Object.assign(box, { choose(id) { chosen = id; paint(); (service(id).key ? key.input : url).focus(); box.scrollIntoView({ block: "center", behavior: "smooth" }); } });
}

function ai() {
  const box = h("div", { class: "stack" });
  const paint = () => {
    const a = S.settings.ai, p = service(a.provider), live = a.enabled && (saved(a.provider) || !p.key);
    const form = keyForm(paint);
    const model = h("select", { "aria-label": "Модель", onchange: (e) => put("ai.model")(e.target.value) }, h("option", { value: a.model }, a.model || "выберется сама"));
    const load = busy("Обновить список", async () => {
      const { items } = await api("ai/models");
      const now = S.settings.ai.model;
      model.replaceChildren(...[...new Set([now, ...items])].map((m) => h("option", { value: m, selected: m === now }, m || "выберется сама")));
      toast(`Связь есть, ${plural(items.length, "модель", "модели", "моделей")}`);
    }, { name: "refresh-cw" });
    box.replaceChildren(...[
      live && h("div", { class: "linked" }, h("span", { class: "badge good" }, icon("check")), h("div", { class: "grow" }, h("b", {}, p.title), h("div", { class: "dim small" }, "Отвечает на вопросы, пересказывает, переводит и сам выполняет команды")), model, load,
        btn("Отключить", run(async () => { if (saved(a.provider) && !confirm(`Стереть ключ ${p.title} с этого компьютера?`)) return; saved(a.provider) ? adopt(await api(`ai/key/${a.provider}`, { method: "DELETE" })) : await save({ ai: { enabled: false } }); paint(); }), { cls: "bad" })),
      h("div", { class: "card" }, h("h3", {}, live ? "Другой сервис или новый ключ" : "Свой ключ"), form),
      h("div", { class: "services" }, S.providers.map((x) => {
        const active = live && x.id === a.provider, ready = x.key && saved(x.id) && !active;
        return h("div", { class: "service", "data-on": active ? "" : null }, h("div", { class: "row" }, h("b", {}, x.title), active ? h("span", { class: "tag good" }, "работает") : ready ? h("span", { class: "tag" }, "ключ сохранён") : null), h("p", { class: "dim small" }, x.note),
          h("div", { class: "row links" }, ready ? h("button", { type: "button", class: "link", onclick: run(async () => { const got = await post("ai/key", { provider: x.id }); adopt(got.settings); toast(`Теперь отвечает ${got.title}`); paint(); }) }, "Переключиться")
            : !active && h("button", { type: "button", class: "link", onclick: () => form.choose(x.id) }, x.key ? "Вставить ключ" : "Указать адрес"), x.site && away(x.site, x.key ? "Получить ключ" : "Скачать", "link")));
      })),
    ].filter(Boolean));
  };
  paint();
  return box;
}

function homeLink() {
  const box = h("div", { class: "card" });
  const paint = (count) => {
    const s = S.settings.home, live = s.url && s.token;
    const url = h("input", { type: "text", value: s.url, placeholder: "http://homeassistant.local:8123", "aria-label": "Адрес Home Assistant", spellcheck: false });
    const token = secret({ placeholder: s.token ? "Токен сохранён" : "Долгосрочный токен", "aria-label": "Токен Home Assistant" });
    box.replaceChildren(h("div", { class: "key-line" }, url, token, busy(live ? "Проверить" : "Подключить", async () => {
      if (!url.value.trim() || !(token.input.value.trim() || s.token)) throw new Error("Нужны адрес и токен");
      await save({ home: { url: url.value.trim(), ...(token.input.value.trim() ? { token: token.input.value.trim() } : {}) } });
      const { items } = await api("home");
      paint(items.length);
    }, { cls: live ? "" : "main" })),
    h("div", { class: "hint" }, live || S.demo ? [count !== undefined ? `Связь есть, ${plural(count, "устройство", "устройства", "устройств")}. ` : "", h("a", { href: "#home" }, "Открыть устройства"), live && [" · ", h("button", { type: "button", class: "link", onclick: async () => { await save({ home: { url: "", token: "" } }); paint(); } }, "Отключить")]]
      : "Токен создаётся в Home Assistant: Профиль → Безопасность → Долгосрочные токены. Потом можно говорить «включи свет в спальне», «сделай лампу на сорок процентов»."));
  };
  paint();
  return box;
}

function obsLink() {
  const s = S.settings.obs;
  const word = secret({ placeholder: s.password ? "Пароль сохранён" : "Пароль", "aria-label": "Пароль OBS", onchange: (e) => put("obs.password")(e.target.value) });
  const note = h("div", { class: "hint" }, "В OBS: Сервис → Настройки сервера WebSocket → включить. Потом: «начни запись», «сцена камера», «сохрани клип».");
  return h("div", { class: "card" }, h("div", { class: "key-line" }, txt("obs.host", { "aria-label": "Адрес OBS" }),
    h("input", { type: "number", class: "short", value: s.port, "aria-label": "Порт OBS", onchange: (e) => put("obs.port")(+e.target.value) }), word,
    busy("Проверить", async () => { const d = await api("obs"); note.textContent = `OBS ${d.version} на связи. Сцены: ${d.scenes.join(", ")}.`; })), note);
}

export async function links(main) {
  main.append(pageOf("Подключения", "Свои ключи и адреса. Без них всё остальное тоже работает: голос и команды интернета не требуют.", null,
    h("section", { class: "section", id: "s-ai" }, h("h2", {}, "Искусственный интеллект"), ai()),
    h("section", { class: "section", id: "s-home" }, h("h2", {}, "Умный дом"), homeLink()),
    h("section", { class: "section", id: "s-obs" }, h("h2", {}, "Стрим и запись в OBS"), obsLink()),
    h("section", { class: "section", id: "s-proxy" }, h("h2", {}, "Прокси"), h("div", { class: "card" }, h("div", { class: "key-line" }, txt("general.proxy", { placeholder: "socks5://127.0.0.1:2080 или http://…", "aria-label": "Адрес прокси", spellcheck: false })),
      h("div", { class: "hint" }, "Для ИИ, погоды и загрузок, если сервис недоступен напрямую. Пусто — как в системе. Локальные адреса идут мимо прокси.")))));
  const target = location.hash.split("/")[1];
  if (target) $(`#s-${target}`)?.scrollIntoView({ block: "start" });
}

// --- поведение ИИ и память: раздел настроек

export function memory() {
  const box = h("div", { class: "stack" });
  const field = h("input", { type: "text", placeholder: "Например: у меня кот Барсик", "aria-label": "Новая запись", maxlength: 300 });
  const write = async (list) => { await save({ ai: { memory: list } }); paint(); };
  const add = () => { const text = field.value.trim(); if (text) { field.value = ""; write([...S.settings.ai.memory, text]); } };
  field.addEventListener("keydown", (e) => { if (e.key === "Enter") add(); });
  const paint = () => box.replaceChildren(...S.settings.ai.memory.map((m, i) => h("div", { class: "item" }, h("div", { class: "grow" }, m), iconBtn("trash-2", `Забыть: ${m}`, () => write(S.settings.ai.memory.filter((_, j) => j !== i))))),
    h("div", { class: "row tight" }, field, btn("Запомнить", add)));
  paint();
  return box;
}

export function aiSettings() {
  const box = h("div", { class: "list" });
  const paint = () => {
    const a = S.settings.ai;
    box.replaceChildren(
      set("Кто отвечает", a.enabled ? `${service(a.provider).title}${a.model ? `, ${a.model}` : ""}` : "ИИ не подключён: на вопросы вне команд ответить некому.", h("a", { class: "btn", href: "#links" }, icon("key-round"), a.enabled ? "Сменить" : "Подключить")),
      set("Отвечать на вопросы", "Всё, что не похоже на команду, уходит в ИИ.", sw("ai.enabled")),
      set("Разрешить выполнять команды", "Сможет сам открывать программы, ставить таймеры и менять громкость. Перед опасным всё равно переспросит.", sw("ai.allow_commands")),
      set("Роль", null, sel("ai.role", S.roles, paint)),
      set("Свои указания для роли", "Пусто — стандартные.", h("textarea", { rows: 3, value: a.roles[a.role] || "", onchange: (e) => { const roles = { ...a.roles, [a.role]: e.target.value.trim() }; if (!roles[a.role]) delete roles[a.role]; save({ ai: { roles } }); } }), true),
      set("Что он о вас помнит", "Голосом: «запомни обо мне, что я не ем мясо». Записи хранятся на этом компьютере и уходят в ИИ вместе с вопросом.", memory(), true));
  };
  paint();
  return box;
}

// --- умный дом

const KIND = {
  light: ["lamp", "Свет"], switch: ["plug", "Розетки и выключатели"], input_boolean: ["plug", "Розетки и выключатели"], cover: ["blinds", "Шторы и ворота"], climate: ["thermometer", "Климат"],
  humidifier: ["droplets", "Климат"], fan: ["fan", "Климат"], media_player: ["tv", "Техника"], vacuum: ["bot", "Техника"], lock: ["lock-keyhole", "Замки"], scene: ["clapperboard", "Сцены"], script: ["clapperboard", "Сцены"],
  sensor: ["gauge", "Датчики"], binary_sensor: ["radio", "Датчики"],
};

export async function home(main) {
  const body = h("div");
  main.append(pageOf("Умный дом", "Голосом: «включи свет в гостиной», «сделай лампу на сорок процентов», «какая температура в спальне».", btn("Обновить", run(() => load()), { name: "refresh-cw" }), body));
  const act = (d, data) => run(async () => { await post(`home/${d.id}`, data); setTimeout(() => load().catch(() => {}), 400); })();
  const card = (d) => {
    const [name] = KIND[d.kind];
    if (d.kind === "scene" || d.kind === "script") return h("button", { type: "button", class: "device scene", onclick: () => { act(d, { on: true }); toast(`Включаю: ${d.title}`); } }, icon(name), h("b", {}, d.title));
    const lock = d.kind === "lock"; // отпереть можно только в самом Home Assistant
    const [min, max, step, unit] = d.kind === "climate" ? [5, 35, 1, "°"] : [0, 100, 5, "%"];
    const level = d.level === null ? null : h("input", {
      type: "range", min, max, step, value: d.level, style: `--fill:${((d.level - min) / (max - min)) * 100}%`, "aria-label": `${d.title}: значение`,
      oninput: (e) => { e.target.style.setProperty("--fill", `${((+e.target.value - min) / (max - min)) * 100}%`); shown.textContent = `${e.target.value}${unit}`; }, onchange: (e) => act(d, { value: +e.target.value }),
    });
    const shown = h("span", { class: "dim small num" }, d.level !== null && d.on !== false ? `${d.state}, ${d.level}${unit}` : d.state);
    return h("div", { class: "device", "data-on": d.on ? "" : null }, h("div", { class: "row tight" }, icon(name), h("div", { class: "grow" }, h("b", {}, d.title), shown),
      d.on !== null && (lock ? d.on && btn("Запереть", () => act(d, { on: false })) : h("input", { type: "checkbox", class: "sw", checked: d.on, "aria-label": d.title, onchange: (e) => act(d, { on: e.target.checked }) }))), level);
  };
  const load = async () => {
    const { items } = await api("home");
    const groups = new Map();
    for (const d of items) { const g = KIND[d.kind]?.[1]; if (g) groups.set(g, [...(groups.get(g) || []), d]); }
    const order = ["Сцены", ...[...groups.keys()].filter((g) => g !== "Сцены" && g !== "Датчики"), "Датчики"].filter((g) => groups.has(g));
    body.replaceChildren(...(order.length ? order.map((g) => section(g, h("div", { class: "devices" }, groups.get(g).map(card)))) : [nothing("house", "Home Assistant на связи, но устройств в нём пока нет.")]));
  };
  try { await load(); } catch (e) { body.replaceChildren(nothing("house", e.message, h("a", { class: "btn main", href: "#links/home" }, "Открыть подключения"))); }
}

