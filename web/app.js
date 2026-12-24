// Интерфейс Jarvis без сборки: здесь меню, быстрый поиск, переходы между страницами и события от программы.

import { $, S, after, api, command, fail, h, icon, now, post, run, save, setBoot } from "./ui.js";
import { talk } from "./home.js";
import { commands, hotkeys, macros, scenarios } from "./auto.js";
import { apps, clips, phone, plans } from "./things.js";
import { home, links } from "./links.js";
import { check, settings, setup } from "./settings.js";

let view = null; // открытая страница: { on(kind, data), leave() }

// --- меню

const GROUPS = [
  ["", [["talk", "Главная", "message-circle"]]],
  ["Автоматизация", [["commands", "Команды", "terminal"], ["scenarios", "Сценарии", "workflow"], ["macros", "Макросы", "mouse-pointer-click"], ["keys", "Клавиши", "keyboard"]]],
  ["Под рукой", [["plans", "Расписание", "calendar-clock"], ["clips", "Буфер", "clipboard-list"], ["apps", "Программы", "layout-grid"], ["home", "Умный дом", "house"], ["phone", "Телефон", "smartphone"]]],
  ["Система", [["links", "Подключения", "key-round"], ["settings", "Настройки", "settings"], ["check", "Проверка", "stethoscope"]]],
];
const PAGE = { talk, commands, scenarios, macros, keys: hotkeys, clips, plans, apps, home, phone, links, settings, check, setup };
// Умный дом есть не у всех: пункт появляется, когда его подключили
const shown = (id) => id !== "home" || S.demo || (S.settings.home.url && S.settings.home.token);

function micText() {
  const v = S.voice, on = S.settings.voice.enabled, name = S.settings.assistant.name;
  if (S.demo) return ["Показ", "микрофон не подключён"];
  if (!on) return ["Микрофон выключен", "нажмите, чтобы включить"];
  if (v.state === "error") return ["Микрофон не работает", v.problem];
  if (now.thinking) return ["Выполняю", ""];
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
    h("button", { class: "find", type: "button", onclick: palette }, icon("search"), h("span", {}, "Найти"), h("kbd", {}, "Ctrl K")),
    ...GROUPS.map(([name, pages]) => h("div", { class: "group" }, name && h("h3", {}, name),
      pages.filter(([id]) => shown(id)).map(([id, label, i]) => h("a", { href: `#${id}`, "aria-current": here === id ? "page" : null }, icon(i), label)))),
    h("button", {
      class: "mic", type: "button", title: sub, "data-state": on ? S.voice.state : "off", disabled: S.demo,
      onclick: () => save({ voice: { enabled: !S.settings.voice.enabled } }),
    }, h("span", { class: "badge" }, icon(on ? "mic" : "mic-off")), h("span", {}, h("b", {}, title), h("span", { class: "small dim" }, sub))),
  );
}

function route() {
  const id = (location.hash.slice(1) || "talk").split("/")[0];
  view = null;
  nav();
  // Каждая страница рисует в своём блоке: опоздавшая не попадёт на экран
  const main = h("div", { class: "view" });
  $("#main").scrollTop = 0;
  $("#main").replaceChildren(main);
  const show = (el) => el?.scrollIntoView({ block: "nearest", inline: "center" });
  show($("#nav [aria-current]"));
  Promise.resolve((PAGE[id] || talk)(main)).then((v) => {
    if (!main.isConnected) return v?.leave?.();
    view = v || {};
    show(main.querySelector(".pick [aria-current]")); // на узком экране разделы — строка с прокруткой
    $("#main").scrollTop = 0;
  }).catch((e) => {
    main.replaceChildren(h("div", { class: "page" }, h("p", {}, e.message), h("p", { class: "row", style: "margin-top:14px" }, h("button", { class: "btn", type: "button", onclick: route }, "Повторить"))));
  });
}

// --- быстрый поиск: разделы, программы, сценарии и любая фраза

async function palette() {
  if ($("dialog[open]")) return;
  const input = h("input", { type: "text", placeholder: "Раздел, программа или команда", "aria-label": "Найти или выполнить", autocomplete: "off" }), list = h("div", { class: "found-list", role: "listbox" });
  const box = h("dialog", { class: "palette" }, h("label", {}, icon("search"), input), list);
  box.addEventListener("close", () => box.remove());
  box.addEventListener("click", (e) => { if (e.target === box) box.close(); });
  let all = GROUPS.flatMap(([, pages]) => pages.filter(([id]) => shown(id)).map(([id, label, i]) => ({ title: label, kind: "раздел", icon: i, words: label, go: () => { location.hash = id; } })));
  let rows = [], at = 0;
  const plain = (s) => s.toLowerCase().replaceAll("ё", "е");
  const choose = (row) => { box.close(); row.go(); };
  const mark = () => [...list.children].forEach((el, i) => { el.setAttribute("aria-selected", String(i === at)); if (i === at) el.scrollIntoView({ block: "nearest" }); });
  const paint = () => {
    const text = input.value.trim(), q = plain(text);
    const score = (r) => { const w = plain(r.words); return w.startsWith(q) ? 0 : w.includes(` ${q}`) ? 1 : w.includes(q) ? 2 : 9; };
    rows = q ? all.map((r) => [score(r), r]).filter(([n]) => n < 9).sort((a, b) => a[0] - b[0]).map(([, r]) => r).slice(0, 8) : all.slice(0, 13);
    if (text) rows.push({ title: `Выполнить «${text}»`, kind: "команда", icon: "corner-down-left", go: () => { location.hash = "talk"; command(text); } });
    at = 0;
    list.replaceChildren(...rows.map((r, i) => h("div", { role: "option", onclick: () => choose(r), onpointermove: () => { if (at !== i) { at = i; mark(); } } }, icon(r.icon), h("span", { class: "grow" }, r.title), h("span", { class: "dim small" }, r.kind))));
    mark();
  };
  input.addEventListener("input", paint);
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") { e.preventDefault(); at = (at + (e.key === "ArrowDown" ? 1 : -1) + rows.length) % rows.length; mark(); }
    if (e.key === "Enter" && rows[at]) { e.preventDefault(); choose(rows[at]); }
  });
  document.body.append(box);
  box.showModal();
  paint();
  const icons = { app: "app-window", game: "gamepad-2", site: "globe", folder: "folder" }, kinds = { app: "программа", game: "игра", site: "сайт", folder: "папка" };
  const [cat, scen] = await Promise.all([api("catalog").catch(() => ({ items: [] })), api("scenarios").catch(() => ({ items: [] }))]);
  all = [...all, ...scen.items.filter((s) => s.enabled).map((s) => ({ title: s.title, kind: "сценарий", icon: "workflow", words: `${s.title} ${s.phrases.join(" ")}`, go: () => { location.hash = "talk"; command(s.phrases[0]); } })),
    ...cat.items.map((i) => ({ title: i.title, kind: kinds[i.kind], icon: icons[i.kind], words: [i.title, ...i.names].join(" "), go: run(() => post("catalog/open", { id: `${i.kind}:${i.id}` })) }))];
  if (box.open) paint();
}
addEventListener("keydown", (e) => { if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.code === "KeyK") { e.preventDefault(); if (S) palette(); } });

// --- оформление

function look() {
  const { theme, accent } = S.settings.appearance, root = document.documentElement;
  root.dataset.theme = theme === "light" || (theme === "auto" && matchMedia("(prefers-color-scheme: light)").matches) ? "light" : "dark";
  if (!/^#[0-9a-f]{6}$/i.test(accent)) return;
  root.style.setProperty("--accent", accent);
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(accent.slice(i, i + 2), 16));
  root.style.setProperty("--on-accent", r * 0.299 + g * 0.587 + b * 0.114 > 140 ? "#1c1406" : "#fff");
}
after.settings = () => { look(); nav(); };

// --- события

function connect() {
  const ws = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws`);
  ws.onmessage = ({ data }) => {
    const d = JSON.parse(data), kind = d.event;
    if (kind === "message") S.log = [...S.log.filter((m) => m.id !== d.id), d].slice(-300);
    else if (kind === "state") { now.thinking = d.state === "thinking"; nav(); }
    else if (kind === "speaking") now.speaking = d.on;
    else if (kind === "voice") { S.voice = d; nav(); }
    else if (kind === "settings") api("boot").then((b) => { S.settings = b.settings; after.settings(); view?.on?.("settings", d); }).catch(() => {});
    else if (kind === "page") location.hash = d.page;
    if (kind !== "settings") view?.on?.(kind, d);
  };
  ws.onclose = () => { now.thinking = now.speaking = false; setTimeout(() => boot().catch(() => ws.onclose()), 1500); };
}

async function boot() {
  setBoot(await api("boot"));
  look();
  connect();
  if (!S.settings.setup_done && !location.hash) location.hash = "setup";
  view?.leave?.();
  route();
}

addEventListener("hashchange", () => { view?.leave?.(); route(); });
matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => S && look());
boot().catch((e) => { fail(e); $("#main").replaceChildren(h("div", { class: "page" }, h("h1", {}, "Нет связи с Jarvis"), h("p", { class: "dim" }, e.message))); });
