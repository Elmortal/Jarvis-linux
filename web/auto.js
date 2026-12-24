// Автоматизация: команды, сценарии, макросы и горячие клавиши.

import { $, api, btn, command, fail, fmt, h, icon, iconBtn, nothing, pageOf, pickRow, plural, post, run, toast } from "./ui.js";

// --- команды

const GROUP = {
  "Мои команды": "sparkles", "Запуск": "app-window", "Окна": "layout-grid", "Звук": "volume-2", "Музыка и видео": "music", "Система": "cpu", "Браузер": "globe", "Поиск": "search", "Текст": "keyboard", "Сведения": "cloud-sun",
  "Разговор": "message-circle", "Время": "timer", "Макросы и клавиши": "mouse-pointer-click", "Заметки и файлы": "notebook-pen", "Стрим": "radio", "Сообщения": "send", "Умный дом": "house", "ИИ": "brain", "Память": "brain",
};

export async function commands(main) {
  const { items, problems } = await api("commands");
  let group = "";
  const pick = h("div", { class: "pick" }), list = h("div", { class: "list" });
  const search = h("input", { type: "search", placeholder: "Найти среди всех команд", "aria-label": "Найти команду", oninput: () => paint() });
  main.append(pageOf("Команды", "Говорить можно по-разному, здесь примеры. К любой команде добавляется своя фраза.", h("a", { class: "btn main", href: "#scenarios" }, icon("plus"), "Своя команда"),
    problems.length > 0 && h("div", { class: "note" }, h("b", {}, "Не всё загрузилось"), problems.map((p) => h("div", { class: "small" }, p))),
    h("div", { class: "split" }, pick, h("div", { class: "stack" }, search, list))));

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
  const row = (c) => {
    const el = h("div", { class: "item wrap" },
      h("div", { class: "grow" }, h("div", { class: "phrase" }, c.example), h("div", { class: "dim small" }, c.title, c.extra.length ? `. Ваши: ${c.extra.join(", ")}` : "")),
      iconBtn("play", `Выполнить: ${c.example}`, () => { command(c.example); toast(`Выполняю: ${c.example}`); }, { disabled: !c.enabled }),
      c.own ? h("a", { class: "icon", href: "#scenarios", title: "Изменить", "aria-label": "Изменить" }, icon("pencil")) : iconBtn("pencil", "Добавить свою фразу", () => { if (!$("textarea", el)) edit(c, el); }),
      h("input", {
        type: "checkbox", class: "sw", checked: c.enabled, "aria-label": `Включена: ${c.title}`,
        onchange: run(async (e) => { c.enabled = e.target.checked; await api(`commands/${c.id}`, { method: "PATCH", body: { enabled: c.enabled } }); paint(); }),
      }));
    return el;
  };
  const plain = (s) => s.toLowerCase().replaceAll("ё", "е");
  const paint = () => {
    const q = plain(search.value.trim()), groups = new Map();
    for (const c of items) groups.set(c.group, (groups.get(c.group) || 0) + 1);
    const order = [...groups].sort((a, b) => (b[0] === "Мои команды") - (a[0] === "Мои команды"));
    group = groups.has(group) ? group : order[0]?.[0];
    pick.replaceChildren(...order.map(([name, count]) => pickRow(name, plural(count, "команда", "команды", "команд"), !q && name === group, () => { group = name; search.value = ""; paint(); $("#main").scrollTop = 0; }, GROUP[name] || "terminal")));
    const rows = items.filter((c) => (q ? plain(`${c.title} ${c.example} ${c.phrases.join(" ")} ${c.extra.join(" ")}`).includes(q) : c.group === group));
    list.replaceChildren(...(rows.length ? rows.map(row) : [nothing("search", "Ничего не нашлось. Свою команду можно собрать в сценариях.")]));
  };
  paint();
}

// --- сценарии

export async function scenarios(main) {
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
    pick.replaceChildren(...items.map((s) => pickRow(s.title, s.enabled ? `«${s.phrases[0]}»` : "выключен", current?.id === s.id,
      () => { if (dirty && !confirm("Изменения не сохранены. Продолжить без них?")) return; dirty = false; current = structuredClone(s); paint(); }, "workflow")));
    editor.replaceChildren(current ? form(current) : nothing("workflow", "Сценариев пока нет. Соберите первый: одна фраза запустит несколько действий."));
  };

  const form = (s) => {
    const touch = () => { dirty = true; };
    const steps = h("div", { class: "steps" });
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
    return h("div", { class: "card form" },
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

// --- макросы

const SPEED = { 0.5: "вдвое медленнее", 1: "как записано", 1.5: "в 1,5 раза быстрее", 2: "вдвое быстрее", 4: "в 4 раза быстрее", 0: "без пауз" };

export async function macros(main) {
  let d = await api("macros"), current = d.items.at(-1)?.id, timer;
  const bar = h("div"), pick = h("div", { class: "pick" }), editor = h("div");
  const title = h("input", { type: "text", placeholder: "название, необязательно", "aria-label": "Название нового макроса", maxlength: 80 });
  main.append(pageOf("Макросы", "Запишите клавиши и мышь один раз, потом повторяйте голосом или одной клавишей.", null, h("div", { class: "stack", style: "gap:20px" }, bar, h("div", { class: "split" }, pick, editor))));

  const paintBar = () => {
    clearInterval(timer);
    const { state, since } = d.status;
    if (!d.support.ok) return bar.replaceChildren(h("div", { class: "note" }, `Запись не работает: ${d.support.detail}. `, d.support.fix && h("code", {}, d.support.fix)));
    if (state === "idle") {
      return bar.replaceChildren(h("div", { class: "card row" }, h("div", { style: "flex:1;min-width:180px" }, title),
        btn("Записать", run(async () => { await post("macros/record", { title: title.value.trim() }); title.value = ""; }), { cls: "main", name: "circle-dot" }),
        h("p", { class: "dim small", style: "flex-basis:100%" }, "В макрос попадает всё, что вы нажимаете, поэтому не вводите пароли во время записи.", d.support.detail.startsWith("с паролем") && " Перед записью система спросит пароль администратора: иначе программам не видно чужих клавиш.")));
    }
    const clock = h("b", { class: "num" });
    const tick = () => { const s = Math.max(0, Math.floor(Date.now() / 1000 - since)); clock.textContent = `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`; };
    if (state === "recording") { tick(); timer = setInterval(tick, 500); }
    bar.replaceChildren(h("div", { class: "card row rec" }, icon("circle-dot"),
      h("div", { style: "flex:1;min-width:180px" }, state === "asking" ? "Жду доступа к клавиатуре…" : ["Идёт запись, ", clock], h("div", { class: "dim small" }, "Закончить можно и голосом: «стоп запись».")),
      btn(state === "asking" ? "Отменить" : "Остановить", run(async () => { await post("macros/finish"); }), { cls: "main", name: "square" })));
  };

  const paint = () => {
    pick.replaceChildren(...d.items.slice().reverse().map((m) => pickRow(m.title, d.status.playing === m.id ? "выполняется" : `${plural(m.count, "действие", "действия", "действий")}, ${fmt.num(m.seconds)} с`, current === m.id, () => { current = m.id; paint(); }, "mouse-pointer-click")));
    const m = d.items.find((x) => x.id === current) || d.items.at(-1);
    editor.replaceChildren(m ? form(m) : nothing("mouse-pointer-click", "Макросов пока нет. Нажмите «Записать» или скажите «запиши макрос вход в игру»."));
  };

  const form = (m) => {
    const put = (patch) => run(async () => { await api(`macros/${m.id}`, { method: "PATCH", body: patch }); await load(); })();
    const number = (key, props) => h("input", { type: "number", value: m[key], ...props, onchange: (e) => put({ [key]: +e.target.value }) });
    const playing = d.status.playing === m.id;
    return h("div", { class: "card form" },
      h("label", { class: "field" }, h("span", {}, "Название"), h("input", { type: "text", value: m.title, maxlength: 80, onchange: (e) => e.target.value.trim() && put({ title: e.target.value }) }),
        h("span", { class: "dim small", style: "font-weight:400" }, `Голосом: «выполни макрос ${m.title.toLowerCase()}».`)),
      h("div", { class: "trio" },
        h("label", { class: "field" }, h("span", {}, "Скорость"), h("select", { onchange: (e) => put({ speed: +e.target.value }) }, Object.entries({ ...SPEED, ...(m.speed in SPEED ? {} : { [m.speed]: `×${m.speed}` }) }).sort((a, b) => (+a[0] || 99) - (+b[0] || 99)).map(([v, t]) => h("option", { value: v, selected: +v === m.speed }, t)))),
        h("label", { class: "field" }, h("span", {}, "Повторить, раз"), number("repeat", { min: 0, max: 100000 }), h("span", { class: "dim small", style: "font-weight:400" }, "0 — пока не остановите")),
        h("label", { class: "field" }, h("span", {}, "Пауза между, с"), number("gap", { min: 0, max: 3600, step: 0.1 }))),
      h("div", { class: "row" },
        playing ? btn("Остановить", run(() => post("macros/stop")), { cls: "main", name: "square" }) : btn("Выполнить через 3 с", run(async () => {
          toast("Переключитесь в нужное окно"); await new Promise((r) => setTimeout(r, 3000)); await post(`macros/${m.id}/play`);
        }), { cls: "main", name: "play" }),
        h("a", { class: "btn", href: `#keys/${m.id}` }, icon("keyboard"), "Назначить клавишу"),
        btn("Удалить", run(async () => { if (confirm(`Удалить макрос «${m.title}»?`)) await api(`macros/${m.id}`, { method: "DELETE" }); }), { name: "trash-2", cls: "bad" })),
      m.clicks && !m.places && h("p", { class: "note", style: "margin:0" }, "Где стоял указатель, записать не удалось: щелчки сработают там, где он окажется."),
      h("div", { class: "field" }, h("span", {}, "Что записано"), h("ol", { class: "lines" }, m.lines.map((l) => h("li", {}, l))), m.count > m.lines.length && h("p", { class: "dim small" }, `и ещё ${m.count - m.lines.length}`)));
  };

  const load = async () => { d = await api("macros"); paintBar(); if (!editor.contains(document.activeElement) || document.activeElement.tagName === "BUTTON") paint(); };
  paintBar(); paint();
  return {
    on(kind, x) {
      if (kind === "macro") current = x.id;
      if (kind === "macro" || kind === "macros") load().catch(fail);
    },
    leave: () => clearInterval(timer),
  };
}

// --- горячие клавиши

const CODES = {
  Escape: "esc", Tab: "tab", Backspace: "backspace", Enter: "enter", Space: "space", CapsLock: "capslock", Insert: "insert", Delete: "delete", Home: "home", End: "end",
  PageUp: "pageup", PageDown: "pagedown", ArrowUp: "up", ArrowDown: "down", ArrowLeft: "left", ArrowRight: "right", Minus: "minus", Equal: "equal", BracketLeft: "[", BracketRight: "]",
  Backslash: "\\", Semicolon: ";", Quote: "'", Backquote: "`", Comma: ",", Period: ".", Slash: "/", IntlBackslash: "<", ContextMenu: "menu", Pause: "pause", ScrollLock: "scrolllock",
  NumLock: "numlock", PrintScreen: "print", NumpadDecimal: "num.", NumpadDivide: "num/", NumpadMultiply: "num*", NumpadSubtract: "numminus", NumpadAdd: "numplus", NumpadEnter: "numenter",
  AudioVolumeMute: "mute", AudioVolumeDown: "volumedown", AudioVolumeUp: "volumeup", MediaPlayPause: "playpause", MediaTrackNext: "next", MediaTrackPrevious: "prev",
};
const keyName = (code) => CODES[code] || (/^Key[A-Z]$/.test(code) ? code[3].toLowerCase() : /^Digit\d$/.test(code) ? code[5] : /^F\d+$/.test(code) ? code.toLowerCase() : /^Numpad\d$/.test(code) ? `num${code[6]}` : "");
const LABEL = {
  esc: "Esc", enter: "Enter", space: "Пробел", up: "↑", down: "↓", left: "←", right: "→", pageup: "Page Up", pagedown: "Page Down", minus: "−", equal: "=", numminus: "Num −", numplus: "Num +",
  numenter: "Num Enter", playpause: "Пауза музыки", next: "Следующий трек", prev: "Предыдущий трек", mute: "Без звука", volumeup: "Громче", volumedown: "Тише", print: "Print Screen",
};
let superName = "Super";
const showKey = (k) => k.split("+").sort((a, b) => (b === "super") - (a === "super")).map((p) => (p === "super" ? superName : LABEL[p] || (/^num[\d./*]$/.test(p) ? `Num ${p[3]}` : p[0].toUpperCase() + p.slice(1)))).join(" + ");

function keyField(b, done) {
  // Сочетание задают нажатием. Пока ждём, занятые программой клавиши отпущены, иначе сюда они не дойдут
  const el = h("button", { type: "button", class: "key", title: "Нажмите, чтобы изменить" });
  const show = () => { el.classList.remove("wait"); el.textContent = b.key ? showKey(b.key) : "Выбрать"; };
  const stop = (set) => { removeEventListener("keydown", down, true); el.removeEventListener("blur", cancel); post("hotkeys/pause", { on: false }).catch(() => {}); show(); if (set) done(); };
  const cancel = () => stop(false);
  const down = (e) => {
    e.preventDefault(); e.stopPropagation();
    if (/^(Control|Shift|Alt|Meta|OS)(Left|Right)?$/.test(e.code)) return;
    const mods = [e.ctrlKey && "ctrl", e.altKey && "alt", e.shiftKey && "shift", e.metaKey && "super"].filter(Boolean);
    if (e.code === "Escape" && !mods.length) return cancel();
    const name = keyName(e.code);
    if (!name) return toast("Эту клавишу назначить нельзя", true);
    if (!mods.length && /^([a-zа-я0-9]|space|enter|backspace|tab)$/.test(name) && !confirm(`Клавиша «${showKey(name)}» перестанет печатать везде, где действует этот набор. Назначить?`)) return cancel();
    b.key = [...mods, name].join("+");
    stop(true);
  };
  el.addEventListener("click", () => {
    el.classList.add("wait"); el.textContent = "Нажмите клавиши…"; el.focus();
    post("hotkeys/pause", { on: true }).catch(fail);
    addEventListener("keydown", down, true); el.addEventListener("blur", cancel);
  });
  show();
  return el;
}

export async function hotkeys(main) {
  let [d, m] = await Promise.all([api("hotkeys"), api("macros")]);
  superName = d.kde ? "Meta" : "Super";
  let items = structuredClone(d.profiles), current = 0, dirty = false;
  const pick = h("div", { class: "pick" }), editor = h("div");
  const info = Object.fromEntries(d.actions.map((a) => [a.name, a]));
  const groups = d.actions.reduce((g, a) => g.set(a.group, [...(g.get(a.group) || []), a]), new Map());
  const wanted = location.hash.split("/")[1];  // пришли из макроса за клавишей
  const game = Object.fromEntries(d.games.map((g) => [g.cls, g.title]));
  main.append(pageOf("Клавиши", "Работают в любом окне. У игры может быть свой набор: он включается, когда её окно активно.",
    btn("Набор для игры", () => { items.push({ id: "", title: "", match: [], enabled: true, keys: [{ key: "", do: m.items.length ? "macro.play" : "key", arg: "" }] }); current = items.length - 1; dirty = true; paint(); }, { name: "plus", cls: "main" }),
    d.note && h("p", { class: "note" }, d.note, " ", h("code", {}, "jarvis press super+alt+z")), h("div", { class: "split" }, pick, editor)));

  const paint = () => {
    pick.replaceChildren(...items.map((p, i) => pickRow(p.title || "Новый набор", !p.enabled ? "выключен" : i && d.active.includes(p.id) ? "сейчас действует" : plural(p.keys.length, "клавиша", "клавиши", "клавиш"), current === i, () => { current = i; paint(); }, i ? "gamepad-2" : "keyboard")));
    editor.replaceChildren(form(items[current], current));
  };

  const form = (p, index) => {
    const touch = () => { dirty = true; };
    const rows = h("div", { class: "stack" }), where = h("div", { class: "chips" });
    const paintRows = () => rows.replaceChildren(...p.keys.map((b, i) => {
      const meta = info[b.do] || { arg: "" };
      const problem = !dirty && d.problems[b.key];
      const arg = b.do === "macro.play" ? h("select", { "aria-label": "Макрос", onchange: (e) => { b.arg = e.target.value; touch(); } }, h("option", { value: "" }, "последний записанный"), m.items.map((x) => h("option", { value: x.id, selected: x.id === b.arg || x.title === b.arg }, x.title)))
        : meta.arg ? h("input", { type: "text", value: b.arg, placeholder: meta.arg, "aria-label": meta.title, oninput: (e) => { b.arg = e.target.value; touch(); } }) : h("span");
      return h("div", { class: "bind" }, keyField(b, () => { touch(); paintRows(); }),
        h("select", { "aria-label": "Действие", class: b.do !== "macro.play" && !meta.arg ? "wide" : null, onchange: (e) => { b.do = e.target.value; b.arg = ""; touch(); paintRows(); } }, [...groups].map(([g, list]) => h("optgroup", { label: g }, list.map((a) => h("option", { value: a.name, selected: a.name === b.do }, a.title))))),
        arg, iconBtn("x", "Убрать", () => { p.keys.splice(i, 1); touch(); paintRows(); }), problem && h("p", { class: "down small" }, `Не работает: ${problem}.`));
    }));
    const paintWhere = () => where.replaceChildren(...p.match.map((rule, i) => h("span", { class: "chip" }, game[rule] || rule.replace(/^title:/, "заголовок: "), iconBtn("x", "Убрать", () => { p.match.splice(i, 1); touch(); paintWhere(); }))));
    paintRows(); paintWhere();
    const add = (value) => {
      value = value.trim(); if (!value) return;
      const cls = d.games.find((g) => g.title.toLowerCase() === value.toLowerCase())?.cls || value.toLowerCase();
      if (!p.match.includes(cls)) p.match.push(cls);
      if (!p.title) { p.title = game[cls] || d.windows.find((w) => w.cls.toLowerCase() === cls)?.title.slice(0, 60) || value; const t = $("input", editor); if (t) t.value = p.title; }
      touch(); paintWhere();
    };
    const pickGame = h("select", { "aria-label": "Добавить игру или окно", onchange: (e) => { add(e.target.value); e.target.value = ""; } }, h("option", { value: "" }, "Добавить игру или окно…"),
      d.windows.length > 0 && h("optgroup", { label: "Недавние окна" }, d.windows.map((w) => h("option", { value: w.cls }, `${w.title.slice(0, 50) || w.cls} (${w.cls})`))),
      d.games.length > 0 && h("optgroup", { label: "Игры Steam" }, d.games.map((g) => h("option", { value: g.cls }, g.title))));
    return h("div", { class: "card form" },
      index > 0 && h("label", { class: "field" }, h("span", {}, "Название"), h("input", { type: "text", value: p.title, placeholder: "Например, Dota 2", oninput: (e) => { p.title = e.target.value; touch(); } })),
      index > 0 && h("div", { class: "field" }, h("span", {}, "Когда действует"), where, pickGame,
        h("input", { type: "text", placeholder: "или класс окна: gamescope, title:minecraft", "aria-label": "Класс окна или часть заголовка", onchange: (e) => { add(e.target.value); e.target.value = ""; } })),
      h("div", { class: "field" }, h("span", {}, "Клавиши"), rows, h("div", { style: "margin-top:7px" }, btn("Добавить клавишу", () => { p.keys.push({ key: "", do: "command", arg: "" }); touch(); paintRows(); }, { name: "plus" }))),
      index > 0 && h("label", { class: "row" }, h("input", { type: "checkbox", class: "sw", checked: p.enabled, onchange: (e) => { p.enabled = e.target.checked; touch(); } }), "Включён"),
      h("div", { class: "row" }, btn("Сохранить", run(async () => {
        const empty = p.keys.some((b) => !b.key);
        if (empty) throw new Error("Выберите сочетание для каждой строки или уберите лишние");
        const got = await api("hotkeys", { method: "PUT", body: { profiles: items } });
        d = { ...d, ...got }; items = structuredClone(d.profiles); dirty = false; paint(); toast("Клавиши сохранены");
      }), { cls: "main" }), index > 0 && btn("Удалить набор", () => { if (confirm(`Удалить «${p.title || "новый набор"}»?`)) { items.splice(index, 1); current = 0; touch(); paint(); toast("Нажмите «Сохранить», чтобы удалить окончательно"); } }, { name: "trash-2", cls: "bad" })));
  };
  if (wanted && m.items.some((x) => x.id === wanted) && !items[0].keys.some((b) => b.arg === wanted)) { items[0].keys.push({ key: "", do: "macro.play", arg: wanted }); dirty = true; }
  paint();
  if (wanted) $(".bind:last-child .key", editor)?.scrollIntoView({ block: "center" });
  return {
    on: (kind) => {
      if (kind !== "hotkeys" || dirty) return;
      api("hotkeys").then((x) => { d = x; if (!dirty && !editor.contains(document.activeElement)) { items = structuredClone(d.profiles); current = Math.min(current, items.length - 1); paint(); } }).catch(fail);
    },
  };
}
