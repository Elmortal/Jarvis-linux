// Главная: разговор, кольцо-часы и сводка справа.

import { $, S, api, btn, command, copy, fmt, h, icon, iconBtn, now, post, run } from "./ui.js";
import { ring } from "./ring.js";

const part = () => { const t = new Date().getHours(); return t < 5 || t >= 23 ? "night" : t < 11 ? "dawn" : t < 17 ? "day" : "dusk"; };
const HELLO = { night: "Доброй ночи", dawn: "Доброе утро", day: "Добрый день", dusk: "Добрый вечер" };

function rich(text) {
  // Блоки кода отдельно, внутри строк — жирный, код и ссылки
  const line = (part) => part.split(/(\*\*.+?\*\*|`[^`\n]+`|https?:\/\/[^\s<>«»"]*[^\s<>«».,;:!?)"])/).map((bit, i) => {
    if (i % 2 === 0) return bit;
    if (bit.startsWith("**")) return h("b", {}, bit.slice(2, -2));
    if (bit.startsWith("`")) return h("code", {}, bit.slice(1, -1));
    return h("a", { href: bit, target: "_blank", rel: "noreferrer" }, bit);
  });
  return text.split(/```\w*\n?/).map((part, i) => (i % 2 ? h("pre", {}, part.trimEnd()) : line(part)));
}

const bubble = (m) => h("div", { class: `say ${m.role} ${m.error ? "error" : ""}`, "data-id": m.id }, rich(m.text),
  m.role === "assistant" && m.text.length > 60 && iconBtn("copy", "Скопировать", () => copy(m.text)));

const IDEAS = [
  ["открой ютуб и сделай громкость 30", "volume-2"], ["напомни через 20 минут выключить духовку", "bell"],
  ["включи на ютубе музыку для работы", "music"], ["сколько будет 15 процентов от 3500", "sparkles"],
];

export function talk(main) {
  const log = h("div", { class: "log", "aria-live": "polite" });
  const input = h("input", { type: "text", placeholder: "Команда или вопрос", "aria-label": "Команда или вопрос", autocomplete: "off", maxLength: 2000 });
  const heard = h("div", { class: "heard" });
  const past = S.log.filter((m) => m.role === "user").map((m) => m.text);
  let at = past.length;
  const send = () => {
    const text = input.value.trim();
    if (!text) return input.focus();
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

  const listen = S.demo ? () => input.focus() : run(() => post("listen"));
  const face = h("canvas", { "aria-hidden": "true" }), clock = h("b", { class: "clock" }), under = h("span");
  const core = h("button", { class: "core", type: "button", "aria-label": S.demo ? "Написать команду" : "Говорить", title: S.demo ? null : "Говорить", onclick: listen }, face, h("span", { class: "face" }, clock, under));
  const circle = ring(face);
  const speak = S.demo ? null : iconBtn("mic", "Говорить", listen, { class: "icon talk-btn" });
  const stop = iconBtn("square", "Остановить", run(() => post("stop")));
  const panel = h("aside", { class: "panel" });
  const root = h("div", { class: "talk", "data-sky": part() }, h("section", { class: "dialog" }, log,
    h("div", { class: "chips favorites" }, S.settings.favorites.map((f) => h("button", { class: "chip", type: "button", onclick: () => command(f) }, f))),
    h("div", { class: "composer" }, input, stop, iconBtn("send", "Отправить", send, { class: `icon ${speak ? "" : "talk-btn"}` }), speak), heard), panel, core);

  const starter = () => h("div", { class: "start" },
    h("h1", {}, `${HELLO[part()]}, ${S.settings.assistant.address}`),
    h("p", {}, S.settings.voice.enabled && S.voice.stt_ready ? `Скажите «${S.settings.assistant.name}» и команду. Можно сразу две: «открой телеграм и сделай потише».` : "Напишите команду. Можно сразу две: «открой телеграм и сделай потише»."),
    h("div", { class: "ideas" }, IDEAS.map(([text, name]) => h("button", { type: "button", onclick: () => command(text) }, icon(name), h("span", {}, text)))));
  const down = () => { log.scrollTop = log.scrollHeight; };
  const quiet = (on) => root.classList.toggle("quiet", on);
  const paint = () => { quiet(!S.log.length); log.replaceChildren(...(S.log.length ? S.log.map(bubble) : [starter()])); down(); };

  let timer = null;
  const tick = () => {
    const time = new Date();
    clock.textContent = fmt.time(time);
    root.dataset.sky = part();
    if (timer && timer.to <= Date.now()) { timer = null; circle.timer(null); }
    const left = timer && Math.ceil((timer.to - Date.now()) / 1000);
    under.textContent = now.speaking ? "Говорю" : now.thinking ? "Выполняю" : S.voice.state === "listening" ? "Слушаю"
      : timer ? `осталось ${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}` : time.toLocaleDateString("ru", { weekday: "long", day: "numeric", month: "long" });
  };
  const marks = () => {
    const on = S.voice.state === "listening";
    speak?.classList.toggle("on", on);
    stop.hidden = !(now.thinking || now.speaking || on);
    circle.mode(now.speaking ? "speaking" : now.thinking ? "thinking" : on ? "listening" : !S.demo && S.voice.state === "error" ? "error" : S.demo || S.settings.voice.enabled ? "rest" : "off");
    tick();
  };

  main.append(root);
  paint();
  circle.start();
  marks();
  const drop = widgets(panel, (items) => {
    const next = items.find((i) => i.kind === "timer");
    timer = next ? { from: new Date(next.created).getTime(), to: new Date(next.at).getTime() } : null;
    circle.timer(timer);
    tick();
  });
  const beat = setInterval(tick, 1000);
  input.focus({ preventScroll: true });
  requestAnimationFrame(() => requestAnimationFrame(() => root.classList.add("ready"))); // до этого кольцо не едет, а стоит на месте

  return {
    leave() { drop(); circle.stop(); clearInterval(beat); },
    on(kind, d) {
      if (kind === "message") {
        const old = log.querySelector(`[data-id="${d.id}"]`);
        quiet(false);
        $(".start", log)?.remove();
        old ? old.replaceWith(bubble(d)) : log.append(bubble(d));
        down();
        if (d.role === "user") heard.textContent = "";
      } else if (kind === "stream") {
        let el = log.querySelector(`[data-id="${d.id}"]`);
        if (d.text === null) return el?.remove();
        if (!el) { quiet(false); $(".start", log)?.remove(); el = h("div", { class: "say assistant live", "data-id": d.id }); log.append(el); }
        el.replaceChildren(...rich(d.text).flat());
        down();
      } else if (kind === "card" && d.kind === "files" && d.items.length > 1) {
        log.append(h("div", { class: "say assistant found" }, d.items.map((f, i) => h("div", {}, `${i + 1}. ${f.name} `, h("span", { class: "dim" }, f.path.replace(/\/[^/]*$/, ""))))));
        down();
      } else if (kind === "card" && d.kind === "disk") {
        const most = Math.max(...d.items.map((f) => f.bytes), 1);
        log.append(h("div", { class: "say assistant found" }, d.items.slice(0, 8).map((f) => [h("div", { class: "kv" }, f.name, h("span", { class: "num dim" }, fmt.size(f.bytes))), bar((f.bytes / most) * 100)])));
        down();
      } else if (kind === "level") circle.level(d.level);
      else if (kind === "heard") heard.textContent = `Услышал: ${d.text}`;
      else if (["voice", "state", "speaking", "settings"].includes(kind)) { circle.refresh(); marks(); }
      else if (kind === "planner") drop.plans();
      else if (kind === "cleared") paint();
    },
  };
}

const bar = (value) => h("div", { class: "bar" }, h("i", { style: `width:${Math.max(0, Math.min(100, value))}%` }));

function skyIcon(code, hour) {
  const night = hour >= 21 || hour < 6;
  if (code <= 1) return night ? "moon" : "sun";
  if (code === 2) return night ? "cloud-moon" : "cloud-sun";
  if (code === 3) return "cloud";
  if (code <= 48) return "cloud-fog";
  if (code <= 57) return "cloud-drizzle";
  if (code >= 95) return "cloud-lightning";
  return (code >= 71 && code <= 77) || code === 85 || code === 86 ? "cloud-snow" : "cloud-rain";
}

function widgets(root, planned) {
  const box = () => h("section", { class: "tile-box", hidden: true });
  const weather = box(), plans = box(), playing = box(), pc = box(), rates = box();
  const show = (el, ...kids) => { el.replaceChildren(...kids.flat()); el.hidden = !kids.length; };
  root.append(weather, playing, plans, pc, rates);

  const load = async () => {
    try {
      const d = await api("info");
      const cell = (name, title, value, text) => h("div", { class: "gauge" }, h("span", { class: "dim small" }, title), h("b", { class: "num" }, text), bar(value));
      show(pc, h("div", { class: "gauges" }, cell("cpu", "Процессор", d.cpu, `${d.cpu}%`), cell("memory-stick", "Память", d.mem, `${d.mem}%`),
        cell("hard-drive", "Диск", d.disk, fmt.size(d.disk_free))));
      pc.title = [d.temp && `Процессор ${Math.round(d.temp)}°`, `на диске свободно ${fmt.size(d.disk_free)} из ${fmt.size(d.disk_total)}`].filter(Boolean).join(", ");
      if (d.playing?.title) show(playing, h("div", { class: "line" }, icon("music"), h("div", {}, d.playing.title, d.playing.artist && h("div", { class: "dim small" }, d.playing.artist))));
      else show(playing);
    } catch { show(pc); }
  };
  const loadPlans = async () => {
    const { items } = await api("planner");
    planned(items);
    if (!items.length) return show(plans);
    show(plans, h("h3", {}, "Ближайшее"), items.slice(0, 3).map((i) => h("a", { class: "line", href: "#plans" }, icon({ reminder: "bell", alarm: "alarm-clock", command: "terminal", timer: "timer" }[i.kind]), h("div", {}, i.text || { alarm: "Будильник", timer: "Таймер" }[i.kind], h("div", { class: "dim small" }, fmt.when(i.at))))));
  };
  load();
  loadPlans().catch(() => {});
  const sky = () => {
    if (!S.settings.general.city) return show(weather, h("a", { class: "line", href: "#settings/general" }, icon("cloud-sun"), h("div", {}, "Погода", h("div", { class: "dim small" }, "укажите город в настройках"))));
    api("weather").then((w) => show(weather,
      h("div", { class: "weather" }, icon(skyIcon(w.code, new Date().getHours())), h("b", {}, fmt.deg(w.temp)), h("div", {}, w.city, h("div", { class: "dim small" }, `${w.sky}, ощущается ${fmt.deg(w.feels)}`))),
      h("div", { class: "hours" }, (w.hours || []).slice(0, 6).map(([hour, temp, code]) => h("div", {}, h("span", { class: "dim" }, `${hour}:00`), icon(skyIcon(code, hour)), h("span", { class: "num" }, fmt.deg(temp))))))).catch(() => show(weather));
  };
  sky();
  api("rates").then(({ items }) => show(rates, h("div", { class: "gauges" }, items.map((r) => h("div", { class: "gauge" }, h("span", { class: "dim small" }, r.code), h("b", { class: "num" }, r.value.toFixed(2).replace(".", ",")),
    h("span", { class: `small num ${r.delta >= 0 ? "up" : "down"}` }, `${r.delta >= 0 ? "+" : "−"}${Math.abs(r.delta).toFixed(2).replace(".", ",")}`)))))).catch(() => {});
  const timers = [setInterval(load, 5000), setInterval(sky, 30 * 6e4)];
  return Object.assign(() => timers.forEach(clearInterval), { plans: () => loadPlans().catch(() => {}) });
}
