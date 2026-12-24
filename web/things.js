// Под рукой: буфер обмена, расписание и заметки, программы, телефон.

import { api, btn, copy, fail, fmt, h, icon, iconBtn, nothing, pageOf, plural, post, put, run, save, section, set, sw, toast, val } from "./ui.js";

/** Открыть текущую страницу заново. */
const again = () => dispatchEvent(new Event("hashchange"));

// --- история буфера обмена

export async function clips(main) {
  let d = await api("clips");
  const search = h("input", { type: "search", placeholder: "Найти", "aria-label": "Найти в истории", oninput: () => paint() }), list = h("div", { class: "list", style: "margin-top:14px" }), note = h("div");
  main.append(pageOf("Буфер обмена", "Всё, что вы копировали. Голосом: «вставь предыдущее», «вставь третье из буфера».",
    btn("Очистить", run(async () => { if (confirm("Стереть историю? Закреплённое останется.")) await post("clips/clear"); }), { name: "trash-2", cls: "bad" }), note, search, list,
    section("Что помнить", h("div", { class: "list" },
      set("Запоминать скопированное", "Пароли из менеджеров паролей в историю не попадают. С телефона историю не видно.", sw("clipboard.enabled")),
      set("Хранить после выключения", "Иначе история живёт в памяти до выхода из программы, на диск пишется только закреплённое.", sw("clipboard.keep")),
      set("Сколько записей помнить", null, h("input", { type: "number", min: 5, max: 1000, value: val("clipboard.limit"), onchange: (e) => put("clipboard.limit")(Math.max(5, Math.min(1000, +e.target.value || 100))) }))))));
  const paint = () => {
    note.replaceChildren(d.note ? h("p", { class: "note" }, d.note) : "");
    const q = search.value.toLowerCase();
    const rows = d.items.filter((i) => !q || i.text.toLowerCase().includes(q)).sort((a, b) => b.pin - a.pin);
    list.replaceChildren(...(rows.length ? rows.map((i) => h("div", { class: "item clip" },
      h("button", { type: "button", class: "grow", title: "Скопировать", onclick: run(async () => { await post(`clips/${i.id}/copy`); toast("Скопировано"); }) }, h("span", {}, i.text.trim().slice(0, 400)),
        h("small", {}, fmt.ago(i.at), i.size > 400 && `, ${plural(i.size, "знак", "знака", "знаков")}`)),
      iconBtn(i.pin ? "pin-off" : "pin", i.pin ? "Открепить" : "Закрепить", run(() => api(`clips/${i.id}`, { method: "PATCH", body: { pin: !i.pin } })), { "aria-pressed": String(i.pin) }),
      iconBtn("trash-2", "Удалить", run(() => api(`clips/${i.id}`, { method: "DELETE" }))))) : [nothing("clipboard-list", q ? "Ничего не нашлось." : "Пока пусто: скопируйте что-нибудь.")]));
  };
  paint();
  return { on: (kind) => { if (kind === "clips") api("clips").then((x) => { d = x; paint(); }).catch(fail); } };
}

// --- расписание и заметки

const PLAN = { reminder: "Напоминание", alarm: "Будильник", command: "Команда", timer: "Таймер" };
const REPEAT = { "": "один раз", daily: "каждый день", weekdays: "по будням", weekends: "по выходным", weekly: "раз в неделю" };

export async function plans(main) {
  const soon = new Date(Date.now() + 36e5 - new Date().getTimezoneOffset() * 6e4).toISOString().slice(0, 16);
  const HINT = { reminder: "о чём напомнить", timer: "название, необязательно", command: "например: включи музыку" };
  const kind = h("select", { "aria-label": "Что сделать", onchange: () => {
    const long = kind.value === "timer" || kind.value === "focus";
    text.placeholder = HINT[kind.value] || ""; text.hidden = !HINT[kind.value];
    at.hidden = repeat.hidden = long; length.hidden = !long;
  } }, h("option", { value: "reminder" }, "Напомнить"), h("option", { value: "timer" }, "Таймер"), h("option", { value: "alarm" }, "Разбудить"),
    h("option", { value: "command" }, "Выполнить команду"), h("option", { value: "focus" }, "Не отвлекаться"));
  const text = h("input", { type: "text", placeholder: "о чём напомнить", "aria-label": "Текст" });
  const at = h("input", { type: "datetime-local", value: soon, "aria-label": "Когда" });
  const repeat = h("select", { "aria-label": "Повтор" }, Object.entries(REPEAT).map(([v, t]) => h("option", { value: v }, t)));
  const minutes = h("input", { type: "number", min: 1, max: 600, value: 25, "aria-label": "Сколько минут" });
  const length = h("label", { class: "row tight", hidden: true }, minutes, "минут");
  const list = h("div", { class: "list" }), notes = h("div", { class: "notes" });
  const note = h("textarea", { rows: 2, placeholder: "Новая заметка", "aria-label": "Новая заметка" });
  const add = run(async () => {
    if (kind.value === "focus") return post("command", { text: `режим фокуса на ${+minutes.value || 25} минут` });
    if (kind.value === "timer") return post("command", { text: `таймер на ${+minutes.value || 25} минут ${text.value}`.trim() }).then(() => { text.value = ""; });
    await post("planner", { kind: kind.value, text: text.value, at: at.value, repeat: repeat.value });
    text.value = "";
  });
  main.append(pageOf("Расписание", "Голосом: «напомни завтра в девять позвонить маме», «таймер на 10 минут».", null,
    h("div", { class: "card stack" },
      h("div", { style: "display:grid;grid-template-columns:repeat(auto-fit,minmax(200px,1fr));gap:10px" }, kind, length, text, at, repeat),
      h("div", {}, btn("Добавить", add, { cls: "main", name: "plus" }))),
    section("Запланировано", list),
    section("Заметки", h("div", { class: "stack" }, note, h("div", {}, btn("Записать", run(async () => { await post("notes", { text: note.value }); note.value = ""; }))), notes))));
  const load = async () => {
    const d = await api("planner");
    list.replaceChildren(...(d.items.length ? d.items.map((i) => h("div", { class: "item" }, h("span", { class: "badge" }, icon({ reminder: "bell", alarm: "alarm-clock", command: "terminal", timer: "timer" }[i.kind])),
      h("div", { class: "grow" }, i.text || PLAN[i.kind], h("div", { class: "dim small" }, fmt.when(i.at), i.repeat ? `, ${REPEAT[i.repeat]}` : "")),
      iconBtn("trash-2", "Удалить", run(() => api(`planner/${i.id}`, { method: "DELETE" }))))) : [nothing("calendar-clock", "Ничего не запланировано.")]));
    if (notes.contains(document.activeElement)) return;
    notes.replaceChildren(...d.notes.map((n) => h("div", { class: "card leaf" },
      h("textarea", { rows: Math.min(8, n.text.split("\n").length + Math.floor(n.text.length / 90)), value: n.text, "aria-label": "Заметка", onchange: run((e) => api(`notes/${n.id}`, { method: "PATCH", body: { text: e.target.value } })) }),
      h("div", { class: "row tight" }, h("span", { class: "dim small grow" }, n.at ? fmt.ago(new Date(n.at) / 1000) : ""), iconBtn("copy", "Скопировать", () => copy(n.text)), iconBtn("trash-2", "Удалить", run(() => api(`notes/${n.id}`, { method: "DELETE" })))))));
  };
  await load();
  return { on: (k) => { if (k === "planner") load().catch(fail); } };
}

// --- программы, игры, снимки

const KIND = { app: ["Программы", "app-window"], game: ["Игры", "gamepad-2"], site: ["Сайты", "globe"], folder: ["Папки", "folder"], shot: ["Снимки экрана", "image"] };

export async function apps(main) {
  let d = await api("catalog"), tab = "app";
  const search = h("input", { type: "search", placeholder: "Найти", "aria-label": "Найти", oninput: () => paint() });
  const tabs = h("div", { class: "seg", role: "tablist", style: "margin:14px 0 18px" }), body = h("div");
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
    tabs.replaceChildren(...Object.entries(KIND).map(([k, [t]]) => h("button", { type: "button", role: "tab", "aria-selected": String(k === tab), onclick: () => { tab = k; paint(); } }, t)));
    if (tab === "shot") {
      const s = await api("shots");
      body.replaceChildren(s.items.length ? h("div", { class: "shots" }, s.items.map((x) => h("a", { href: `/api/shots/${encodeURIComponent(x.name)}`, target: "_blank" }, h("img", { src: `/api/shots/${encodeURIComponent(x.name)}`, loading: "lazy", alt: x.name }), new Date(x.at * 1000).toLocaleString("ru", { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" }))))
        : nothing("camera", `Снимков пока нет. Скажите «сделай скриншот» — он сохранится в ${s.folder}.`));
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
    })) : nothing(KIND[tab][1], tab === "game" ? "Игр не нашлось. Поддерживаются Steam, Lutris и игры из меню программ." : "Ничего не нашлось."));
  };
  paint();
}

// --- телефон

export async function phone(main) {
  const d = await api("remote");
  const toggle = h("input", { type: "checkbox", class: "sw", checked: d.enabled, "aria-label": "Доступ с телефона", onchange: async (e) => { await save({ remote: { enabled: e.target.checked } }); setTimeout(again, 700); } });
  main.append(pageOf("Телефон", "Управление с телефона через браузер, без установки. Оба устройства должны быть в одной домашней сети.", null,
    h("div", { class: "list" }, h("label", { class: "set" }, h("div", {}, "Доступ с телефона", h("div", { class: "hint" }, "Открывает порт в локальной сети. С телефона доступны только команды: настройки и ключи не видны.")), toggle)),
    d.enabled && h("section", { class: "section" }, h("div", { class: "card row", style: "gap:28px;align-items:flex-start" },
      h("div", { class: "qr", innerHTML: d.qr }),
      h("div", { class: "stack", style: "max-width:380px" }, h("p", {}, "Наведите камеру телефона на код. Ссылка работает как ключ, никому её не пересылайте."), h("code", {}, d.url.replace(/\?t=.*/, "")),
        d.firewall ? h("div", { class: "note stack" }, h("div", {}, "В системе включён межсетевой экран ufw. Если страница на телефоне не открывается, выполните в терминале:"),
          h("div", { class: "row", style: "flex-wrap:nowrap" }, h("code", { class: "grow" }, d.firewall), iconBtn("copy", "Скопировать команду", () => copy(d.firewall))))
          : h("p", { class: "dim small" }, `Если страница не открывается, разрешите в брандмауэре порт ${new URL(d.url).port}.`),
        h("div", {}, btn("Отозвать доступ", run(async () => { await post("remote/reset"); toast("Старая ссылка больше не работает"); again(); }), { cls: "bad" })))))));
}
