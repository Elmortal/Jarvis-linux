// Общее для всех страниц: узлы DOM, запросы, состояние и поля настроек.

export const $ = (s, root = document) => root.querySelector(s);
const SVG = "http://www.w3.org/2000/svg";

export function h(tag, props, ...kids) {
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

export function icon(name) {
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("class", "i");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS(SVG, "use");
  use.setAttribute("href", `/static/icons.svg#${name}`);
  svg.append(use);
  return svg;
}

export const iconBtn = (name, label, onclick, props = {}) =>
  h("button", { class: "icon", type: "button", title: label, "aria-label": label, onclick, ...props }, icon(name));
export const btn = (label, onclick, { name, cls = "", ...props } = {}) =>
  h("button", { class: `btn ${cls}`, type: "button", onclick, ...props }, name && icon(name), label);
export const away = (href, label, cls = "") => h("a", { class: cls, href, target: "_blank", rel: "noreferrer" }, label, icon("external-link"));

export async function api(path, { method = "GET", body } = {}) {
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
export const post = (path, body = {}) => api(path, { method: "POST", body });

export function toast(text, bad = false) {
  const el = h("div", { class: `toast ${bad ? "bad" : ""}` }, icon(bad ? "triangle-alert" : "check"), h("span", {}, text));
  $("#toasts").append(el);
  setTimeout(() => el.remove(), bad ? 7000 : 3000);
}
export const fail = (e) => toast(e.message, true);
export const run = (fn) => async (...args) => { try { return await fn(...args); } catch (e) { fail(e); } };
/** Пока запрос идёт, кнопка занята: второй раз её не нажать. */
export const busy = (label, fn, props = {}) => {
  const el = btn(label, async () => {
    el.disabled = true; el.classList.add("wait");
    try { await fn(); } catch (e) { fail(e); } finally { el.disabled = false; el.classList.remove("wait"); }
  }, props);
  return el;
};
export const copy = (text) => navigator.clipboard.writeText(text).then(() => toast("Скопировано"), () => toast("Не получилось скопировать", true));

// --- состояние

export let S = null; // ответ /api/boot
export const now = { thinking: false, speaking: false };
export const setBoot = (data) => { S = data; };
/** Перерисовывает оформление и меню после смены настроек; задаёт app.js. */
export const after = { settings() {} };

export const adopt = (settings) => { S.settings = settings; after.settings(); };
export const save = run(async (patch) => adopt(await api("settings", { method: "PATCH", body: patch })));
export const command = run((text) => post("command", { text }));

export const fmt = {
  deg: (n) => `${n > 0 ? "+" : n < 0 ? "−" : ""}${Math.abs(n)}°`,
  time: (d) => d.toLocaleTimeString("ru", { hour: "2-digit", minute: "2-digit" }),
  when(iso) {
    const d = new Date(iso), days = Math.round((new Date(d).setHours(0, 0, 0, 0) - new Date().setHours(0, 0, 0, 0)) / 864e5);
    const day = days === 0 ? "сегодня" : days === 1 ? "завтра" : d.toLocaleDateString("ru", { day: "numeric", month: "long" });
    return `${day} в ${fmt.time(d)}`;
  },
  num: (n) => String(n).replace(".", ","),
  ago(ts) {
    const min = Math.floor((Date.now() / 1000 - ts) / 60);
    if (min < 1) return "только что";
    if (min < 60) return `${min} мин назад`;
    const d = new Date(ts * 1000);
    return d.toDateString() === new Date().toDateString() ? `в ${fmt.time(d)}` : `${d.toLocaleDateString("ru", { day: "numeric", month: "long" })} в ${fmt.time(d)}`;
  },
  size: (n) => (n >= 1e9 ? `${(n / 1e9).toFixed(1).replace(".", ",")} ГБ` : `${Math.max(1, Math.round(n / 1e6))} МБ`),
};
export const plural = (n, one, few, many) => `${n} ${n % 10 === 1 && n % 100 !== 11 ? one : n % 10 >= 2 && n % 10 <= 4 && (n % 100 < 12 || n % 100 > 14) ? few : many}`;

// --- разметка страниц и поля

export const pageOf = (title, hint, action, ...rest) =>
  h("div", { class: "page" }, h("div", { class: "head" }, h("div", {}, h("h1", {}, title), hint && h("p", {}, hint)), action), ...rest);
export const section = (title, ...rest) => h("section", { class: "section" }, h("h2", {}, title), ...rest);
export const nothing = (name, text, ...rest) => h("div", { class: "nothing" }, icon(name), h("p", {}, text), ...rest);
/** Список слева, выбранное справа. */
export const picked = (items) => h("div", { class: "pick" }, items);
export const pickRow = (title, sub, on, onclick, name) =>
  h("button", { type: "button", "aria-current": on ? "true" : null, onclick }, name && icon(name), h("span", {}, title, sub && h("small", {}, sub)));

export const val = (path) => path.split(".").reduce((o, k) => o?.[k], S.settings);
export const patchOf = (path, v) => path.split(".").reduceRight((acc, k) => ({ [k]: acc }), v);
export const put = (path) => (v) => save(patchOf(path, v));

export const set = (title, hint, control, wide) =>
  h(control?.matches?.("input,select,textarea") ? "label" : "div", { class: `set ${wide ? "wide" : ""}` }, h("div", {}, title, hint && h("div", { class: "hint" }, hint)), control);
export const sw = (path) => h("input", { type: "checkbox", class: "sw", checked: val(path), onchange: (e) => put(path)(e.target.checked) });
export const txt = (path, props = {}) => h("input", { type: "text", value: val(path) ?? "", onchange: (e) => put(path)(e.target.value.trim()), ...props });
/** Варианты — словарь или список {id, title}. */
export const sel = (path, options, then) => {
  const rows = Array.isArray(options) ? options.map((o) => [o.id, o.title]) : Object.entries(options);
  return h("select", { onchange: async (e) => { await put(path)(e.target.value); then?.(); } }, rows.map(([v, t]) => h("option", { value: v, selected: v === val(path) }, t)));
};
/** Несколько вариантов на виду вместо раскрывающегося списка. */
export const choice = (path, options) => {
  const box = h("div", { class: "seg", role: "radiogroup" });
  const paint = () => box.replaceChildren(...Object.entries(options).map(([v, t]) =>
    h("button", { type: "button", role: "radio", "aria-checked": String(val(path) === v), onclick: async () => { await put(path)(v); paint(); } }, t)));
  paint();
  return box;
};
const span = (v, min, max) => `${((v - min) / (max - min)) * 100}%`;
export const range = (path, min, max, step, show = (v) => `${Math.round(v * 100)}%`) => {
  const out = h("output", { class: "num dim" }, show(val(path)));
  const input = h("input", {
    type: "range", min, max, step, value: val(path), style: `--fill:${span(val(path), min, max)}`,
    oninput: (e) => { out.textContent = show(+e.target.value); e.target.style.setProperty("--fill", span(+e.target.value, min, max)); }, onchange: (e) => put(path)(+e.target.value),
  });
  return h("div", { class: "slide" }, input, out);
};
/** Поле для ключа: значение не показываем, пока не попросят. */
export const secret = (props = {}) => {
  const input = h("input", { type: "password", autocomplete: "off", spellcheck: false, ...props });
  const eye = iconBtn("eye", "Показать", () => {
    const shown = input.type === "text";
    input.type = shown ? "password" : "text";
    eye.replaceChildren(icon(shown ? "eye" : "eye-off"));
    eye.title = shown ? "Показать" : "Скрыть";
    eye.setAttribute("aria-label", eye.title);
  });
  return Object.assign(h("div", { class: "secret" }, input, eye), { input });
};
