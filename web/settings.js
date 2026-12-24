// Настройки, проверка компьютера и первый запуск.

import { $, S, adopt, api, btn, choice, copy, fail, h, icon, iconBtn, pageOf, pickRow, post, put, range, run, save, section, sel, set, setBoot, sw, toast, txt } from "./ui.js";
import { aiSettings, keyForm } from "./links.js";

function modelList(kind, items, repaint) {
  const path = kind === "stt" ? "stt" : "tts";
  return h("div", { class: "models", role: "radiogroup" }, items.filter((m) => m.kind === kind).map((m) => {
    const used = S.settings.voice[path] === m.id, loading = m.progress !== null && m.progress !== undefined;
    const act = loading ? h("span", { class: "dim num", "data-dl": m.id }, `${m.progress}%`)
      : !m.installed ? btn(`Скачать, ${Math.round(m.bytes / 1e6)} МБ`, run(async () => { await post(`models/${m.id}`); if (kind === "stt") await post("models/silero-vad"); repaint(); }), { name: "download" })
      : [kind === "tts" && btn("Послушать", run(async () => { await save({ voice: { tts: m.id } }); repaint(); await post("voice/preview"); }), { name: "volume-2" }),
        !used && iconBtn("trash-2", `Удалить с диска: ${m.title}`, run(async () => { await api(`models/${m.id}`, { method: "DELETE" }); repaint(); }))];
    return h("div", { class: "model", "data-on": used ? "" : null }, h("input", { type: "radio", name: kind, id: `m-${m.id}`, checked: used, disabled: !m.installed, onchange: async () => { await put(`voice.${path}`)(m.id); repaint(); } }),
      h("label", { for: `m-${m.id}`, class: "grow" }, m.title, h("div", { class: "dim small" }, m.note)), act);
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
      S.settings.assistant.heard_as.length ? h("span", { class: "small dim" }, `Запомнено: ${S.settings.assistant.heard_as.join(", ")} `, h("button", { class: "link", type: "button", onclick: async () => { await save({ assistant: { heard_as: [] } }); paint(); } }, "забыть")) : null)]));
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

const DEVICE = { headphones: "headphones", speakers: "speaker", tv: "tv" };

function outputs() {
  const list = h("div", { class: "models" });
  const load = run(async () => {
    const { items } = await api("outputs").catch((e) => { list.replaceChildren(h("p", { class: "dim" }, e.message)); return { items: null }; });
    if (!items) return;
    list.replaceChildren(...items.map((o) => h("div", { class: "model", "data-on": o.active ? "" : null }, h("input", { type: "radio", name: "outputs", checked: o.active, "aria-label": o.title, onchange: run(async () => { toast((await post("outputs", { id: o.id })).text); }) }), icon(DEVICE[o.kind] || "volume-2"),
      h("div", { class: "grow" }, o.title), h("input", { type: "text", style: "max-width:230px", value: o.name, placeholder: "своё название", "aria-label": `Своё название: ${o.title}`, onchange: (e) => {
        const names = { ...S.settings.sound.names, [o.id]: e.target.value.trim() };
        if (!names[o.id]) delete names[o.id];
        save({ sound: { names } });
      } }))));
    if (!items.length) list.append(h("p", { class: "dim" }, "Устройств для звука не нашлось."));
  });
  load();
  outputs.load = load;
  return list;
}

function contacts() {
  const box = h("div", { class: "stack" });
  const name = h("input", { type: "text", placeholder: "Имя: Петя", "aria-label": "Имя" }), tg = h("input", { type: "text", placeholder: "ник или +79…", "aria-label": "Ник или телефон" });
  const paint = () => box.replaceChildren(...S.settings.contacts.map((c, i) => h("div", { class: "item" }, h("div", { class: "grow" }, c.name, " ", h("span", { class: "dim" }, c.telegram)),
    iconBtn("trash-2", `Удалить: ${c.name}`, async () => { await save({ contacts: S.settings.contacts.filter((_, j) => j !== i) }); paint(); }))),
    h("div", { class: "row tight" }, name, tg, btn("Добавить", async () => {
      if (!name.value.trim() || !tg.value.trim()) return toast("Впишите имя и ник", true);
      await save({ contacts: [...S.settings.contacts, { name: name.value.trim(), telegram: tg.value.trim() }] });
      name.value = tg.value = ""; paint();
    })));
  paint();
  return box;
}

const ACCENTS = { "#ffb454": "Янтарь", "#ff8f6b": "Коралл", "#f2cf5b": "Лимон", "#7fd99a": "Мята", "#5fd0d8": "Бирюза", "#79b8ff": "Небо", "#c3b1ff": "Сирень", "#ff9ec4": "Роза" };

function colors() {
  const box = h("div", { class: "swatches" });
  const paint = () => {
    const now = S.settings.appearance.accent.toLowerCase(), own = !(now in ACCENTS);
    const pick = async (color) => { await put("appearance.accent")(color); paint(); };
    box.replaceChildren(...Object.entries(ACCENTS).map(([color, title]) => h("button", { type: "button", style: `--c:${color}`, title, "aria-label": title, "aria-pressed": String(now === color), onclick: () => pick(color) })),
      h("label", { class: "own", title: "Свой цвет", "aria-pressed": String(own), style: own ? `--c:${now}` : null }, icon("palette"), h("input", { type: "color", value: now, "aria-label": "Свой цвет", onchange: (e) => pick(e.target.value) })));
  };
  paint();
  return box;
}

const list = (...rows) => h("div", { class: "list" }, rows);
const lines = (text) => text.split("\n").map((x) => x.trim()).filter(Boolean);

const SECTIONS = {
  general: ["Основное", "sliders-horizontal", () => [list(
    set("Имя ассистента", "Показывается в окне и в ответах.", txt("assistant.name")),
    set("На что откликается", "Через запятую. Короткие слова будут срабатывать случайно.", h("input", { type: "text", value: S.settings.assistant.wake_words.join(", "), onchange: (e) => save({ assistant: { wake_words: e.target.value.toLowerCase().split(",").map((x) => x.trim()).filter(Boolean) } }) })),
    set("Как обращаться к вам", null, txt("assistant.address")),
    set("Город", "Для погоды на главной и по голосу.", txt("general.city", { placeholder: "Москва" })),
    set("Поиск", null, choice("general.search", { yandex: "Яндекс", google: "Google", duckduckgo: "DuckDuckGo" })),
    set("Музыка", "Откроется по «включи музыку», если проигрыватель не запущен.", txt("general.music_url", { type: "url" })),
    set("Папка для снимков экрана", "Пусто — стандартная папка изображений.", txt("general.screenshots_dir", { placeholder: "~/Pictures" })),
    set("Быстрые команды", "Кнопки над строкой ввода и на телефоне, по одной на строку.", h("textarea", { rows: 4, value: S.settings.favorites.join("\n"), onchange: (e) => save({ favorites: lines(e.target.value) }) })),
  ), list(
    set("Запускать вместе с сеансом", null, sw("general.autostart")),
    set("Переспрашивать перед опасным", "Выключение, перезагрузка, очистка корзины, начало стрима.", sw("general.confirm_power")),
  )]],

  voice: ["Голос и микрофон", "mic", async (s) => {
    const [mods, devs] = await Promise.all([api("models"), api("devices").catch(() => ({ items: [] }))]);
    const voices = h("div"), stt = h("div");
    const fill = ({ items }) => { voices.replaceChildren(modelList("tts", items, repaint)); stt.replaceChildren(modelList("stt", items, repaint)); };
    const repaint = async () => fill(await api("models"));
    fill(mods);
    return [{ on(kind, d) {
      if (kind === "heard") trainer.on?.(d);
      if (kind !== "download") return;
      if (d.error) toast(d.error, true);
      const el = $(`[data-dl="${d.id}"]`);
      if (d.percent === null) repaint().catch(fail);
      else if (el) el.textContent = `${d.percent}%`;
    } }, list(
      set("Микрофон", "Звук обрабатывается на этом компьютере и никуда не отправляется.", sw("voice.enabled")),
      set("Только по кнопке", "Микрофон включается кнопкой «Говорить», сочетанием клавиш или командой jarvis listen.", sw("voice.push_to_talk")),
      set("Устройство", null, h("select", { onchange: (e) => put("voice.input_device")(e.target.value) }, h("option", { value: "" }, "По умолчанию"), devs.items.map((d) => h("option", { value: d.id, selected: d.id === s.voice.input_device }, d.title)))),
      set("Чувствительность", "Меньше, если реагирует на шум. Больше, если не слышит.", range("voice.sensitivity", 0, 1, 0.05)),
      set("Ждать продолжения", "Сколько после ответа принимать команду без имени.", range("assistant.follow_up_seconds", 0, 30, 1, (v) => (v ? `${v} с` : "не ждать"))),
      set("Двойной хлопок", "Команда, которую он выполнит. Пусто — выключено.", txt("voice.clap", { placeholder: "например: включи музыку" })),
      set("Подстроить под мой голос", "Ассистент запомнит, как распознаётся его имя именно у вас. Помогает, если он откликается через раз.", trainer(), true),
    ), h("h3", {}, "Распознавание речи"), stt, h("h3", {}, "Голос ответов"), voices, list(
      set("Что озвучивать", null, choice("assistant.replies", { all: "Всё", answers: "Полезное", off: "Ничего" })),
      set("Скорость речи", null, range("voice.speed", 0.7, 1.6, 0.05, (v) => `×${v.toFixed(2).replace(".", ",")}`)),
      set("Громкость речи", null, range("voice.volume", 0.2, 1, 0.05)),
      set("Звуковые сигналы", "Короткий звук, когда он начал слушать.", sw("voice.chime")),
    )];
  }],

  sound: ["Куда идёт звук", "headphones", () => [{ on: (kind) => { if (kind === "outputs") outputs.load(); } },
    h("p", { class: "dim" }, "Голосом: «включи наушники», «звук на колонки», «смени устройство звука». Если устройств несколько, дайте им свои названия."), outputs()]],

  ai: ["ИИ и память", "brain", () => [aiSettings()]],

  look: ["Оформление", "palette", () => [list(
    set("Тема", null, choice("appearance.theme", { dark: "Тёмная", light: "Светлая", auto: "Как в системе" })),
    set("Цвет", "Кольцо, кнопки и выделение, в том числе на телефоне.", colors()),
  )]],

  contacts: ["Контакты", "users", () => [h("p", { class: "dim" }, "«Напиши Пете скоро буду» откроет чат в Telegram с готовым текстом. Отправит его слово «отправь»."), h("div", { class: "card" }, contacts())]],

  copy: ["Копия и выход", "download", () => [list(
    set("Резервная копия", "Настройки, сценарии, макросы, клавиши, заметки и расписание. Ключей и паролей от сервисов в файле нет, но макросы сохраняются как записаны: со всем, что вы в них напечатали.", h("div", { class: "row" }, h("a", { class: "btn", href: "/api/export", download: "" }, icon("download"), "Сохранить"),
      h("label", { class: "btn" }, icon("upload"), "Загрузить", h("input", { type: "file", accept: ".json", hidden: true, onchange: run(async (e) => {
        const file = e.target.files[0];
        if (!file || !confirm("Текущие настройки и сценарии будут заменены. Продолжить?")) return;
        await post("import", JSON.parse(await file.text()));
        setBoot(await api("boot")); adopt(S.settings); toast("Настройки загружены");
      }) }))), true),
    set("Очистить разговор", "Убирает историю с экрана и из памяти ИИ.", btn("Очистить", run(async () => { await post("ai/clear"); S.log = []; toast("Очищено"); }))),
    set("Завершить работу", "Ассистент перестанет слушать до следующего запуска.", btn("Выключить", run(async () => { await post("quit"); document.body.replaceChildren(h("div", { class: "page" }, h("h1", {}, "Jarvis выключен"), h("p", { class: "dim" }, "Запустить снова можно из меню программ."))); }), { name: "power", cls: "bad" })),
  )]],
};

export async function settings(main) {
  const id = location.hash.split("/")[1] in SECTIONS ? location.hash.split("/")[1] : "general";
  const [title, , build] = SECTIONS[id];
  const body = h("div", { class: "stack blocks" }, h("h2", {}, title));
  main.append(pageOf("Настройки", null, null, h("div", { class: "split" },
    h("div", { class: "pick" }, Object.entries(SECTIONS).map(([key, [name, sign]]) => pickRow(name, "", key === id, () => { location.hash = `settings/${key}`; }, sign))), body)));
  const parts = await build(S.settings);
  const live = parts.find((p) => !(p instanceof Node));
  body.append(...parts.filter((p) => p instanceof Node));
  return live;
}

// --- проверка

export async function check(main) {
  const again = btn("Проверить снова", () => dispatchEvent(new Event("hashchange")), { name: "refresh-cw" });
  const body = h("div", {}, h("p", { class: "dim" }, "Проверяю…"));
  main.append(pageOf("Проверка", `${S.distro}. ${S.session}. Jarvis ${S.version}`, again, body));
  const d = await api("doctor");
  const broken = d.items.filter((c) => !c.ok && c.need).length, extra = d.items.filter((c) => !c.ok && !c.need).length;
  const row = (c) => h("div", { class: "item top" }, h("span", { class: `badge ${c.ok ? "good" : c.need ? "bad" : ""}` }, icon(c.ok ? "check" : c.need ? "x" : "triangle-alert")),
    h("div", { class: "grow" }, c.title, h("div", { class: "dim small" }, c.detail), c.fix && h("div", { class: "row tight fix" }, h("code", {}, c.fix), iconBtn("copy", "Скопировать команду", () => copy(c.fix)))));
  const rank = (c) => (c.ok ? 2 : c.need ? 0 : 1);
  body.replaceChildren(h("p", { class: `verdict ${broken ? "bad" : "good"}` }, broken ? "Без отмеченного красным часть возможностей не работает. Под каждой строкой — что сделать." : extra ? "Главное работает. Остальное по желанию." : "Всё работает."),
    h("div", { class: "list" }, d.items.slice().sort((a, b) => rank(a) - rank(b)).map(row)),
    section("Кнопка «Говорить» на клавиатуре", h("p", { class: "dim" }, "Назначьте сочетание в разделе «Клавиши» или в настройках окружения:"), h("code", {}, d.listen_hint)),
    d.autostart_hint ? section("Автозапуск", h("p", { class: "dim" }, "Ваше окружение не читает общий автозапуск. Добавьте строку:"), h("code", {}, d.autostart_hint)) : "");
}

// --- первый запуск

export async function setup(main) {
  const { items } = await api("models");
  const chosen = { stt: S.settings.voice.stt, tts: S.settings.voice.tts };
  const missing = () => ["silero-vad", chosen.stt, chosen.tts].filter((id) => !items.find((m) => m.id === id)?.installed);
  const progress = h("div", { class: "dim num" });
  const pick = (kind) => h("div", { class: "models", role: "radiogroup" }, items.filter((m) => m.kind === kind).map((m) => h("label", { class: "model" },
    h("input", { type: "radio", name: `s-${kind}`, checked: chosen[kind] === m.id, onchange: () => { chosen[kind] = m.id; label(); } }), h("span", { class: "grow" }, m.title, h("span", { class: "dim small", style: "display:block" }, m.note)),
    h("span", { class: "dim small num" }, m.installed ? "уже скачана" : `${Math.round(m.bytes / 1e6)} МБ`))));
  const waiting = new Set();
  const go = btn("", run(async () => {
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
  const ai = h("div", { class: "card" }), form = keyForm(({ title }) => ai.replaceChildren(h("div", { class: "row" }, h("span", { class: "badge good" }, icon("check")), `${title} подключён`)));
  ai.append(form);
  main.append(pageOf("Знакомство", missing().length ? "Выберите голос и скачайте модели. После этого голосовые команды работают без интернета." : "Модели уже скачаны. Осталось познакомиться.",
    btn("Пропустить", async () => { await save({ setup_done: true }); location.hash = "talk"; }),
    section("О вас", list(set("Как к вам обращаться", null, txt("assistant.address")), set("Город", "Для погоды, можно указать позже.", txt("general.city", { placeholder: "Москва" })))),
    section("Распознавание речи", pick("stt")), section("Голос ответов", pick("tts")),
    section("Свой ключ ИИ", h("p", { class: "dim" }, "Необязательно. С ключом ассистент отвечает на любые вопросы, пересказывает и переводит. Подключить можно и потом."), ai),
    h("div", { class: "row finish" }, go, progress)));
  return {
    on(kind, d) {
      if (kind !== "download") return;
      if (d.error) { toast(d.error, true); go.disabled = false; waiting.clear(); progress.textContent = ""; return; }
      if (d.percent === null) { waiting.delete(d.id); if (!waiting.size && go.disabled) done(); }
      else progress.textContent = `${items.find((m) => m.id === d.id)?.title || "Движок речи"}: ${d.percent}%`;
    },
  };
}
