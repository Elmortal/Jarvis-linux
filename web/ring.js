// Кольцо из звуковых полос. В покое — секундная стрелка, при речи — громкость, при таймере — сколько осталось.

const TICKS = 120, HALF = TICKS / 2, SIZE = 360, INNER = 126, TURN = Math.PI * 2;

export function ring(canvas) {
  const paint = canvas.getContext("2d");
  const calm = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const levels = new Array(HALF + 1).fill(0); // звук расходится от верхней точки в обе стороны
  const length = new Float32Array(TICKS).fill(4);
  let mode = "rest", timer = null, colors = {}, wait = 0, frame = 0, seen = 0;

  const scale = Math.min(3, (window.devicePixelRatio || 1) * 1.15);
  canvas.width = canvas.height = Math.round(SIZE * scale);

  const readColors = () => {
    const css = getComputedStyle(canvas);
    colors = Object.fromEntries(["good", "text", "bad"].map((n) => [n, css.getPropertyValue(`--${n}`).trim()]));
    colors.accent = css.color; // на светлом фоне темнее, чем цвет кнопок
  };

  // Чего полоса хочет достичь: [длина, яркость, цвет]
  const aim = (i, t, second) => {
    const level = levels[Math.min(i, TICKS - i)];
    if (mode === "listening") return [9 + level * 40, 0.45 + level * 0.55, "good"];
    if (mode === "thinking") {
      const heat = 1 - ((t * 70 - i + TICKS * 1000) % (TICKS / 3)) / (TICKS / 3);
      return [8 + heat * heat * 18, 0.18 + heat * 0.82, "accent"];
    }
    if (mode === "speaking") {
      const a = (i / TICKS) * TURN;
      const wave = Math.abs(Math.sin(a * 5 + t * 6) + Math.sin(a * 9 - t * 4.3) + Math.sin(a * 14 + t * 8.1)) / 3;
      return [8 + wave * 34 * (0.65 + 0.35 * Math.sin(t * 5.2)), 0.5 + wave * 0.5, "accent"];
    }
    const base = i % 10 === 0 ? 14 : 8;
    const tail = 1 - ((second * 2 - i + TICKS) % TICKS) / 34;
    const heat = mode === "off" ? 0 : Math.max(0, tail, level);
    return [base + Math.max(0, tail) * (mode === "off" ? 0 : 8) + level * 26, (mode === "off" ? 0.16 : 0.24) + heat * 0.76, heat > 0.02 ? "accent" : "text"];
  };

  const draw = (stamp) => {
    if (!canvas.isConnected) return;
    if (stamp - seen > 1000 || !colors.text) { readColors(); seen = stamp; }
    const t = stamp / 1000, date = new Date(), second = date.getSeconds() + (calm ? 0 : date.getMilliseconds() / 1000);
    paint.setTransform(scale, 0, 0, scale, 0, 0);
    paint.clearRect(0, 0, SIZE, SIZE);
    paint.translate(SIZE / 2, SIZE / 2);
    paint.lineCap = "round";
    paint.lineWidth = 2.8;
    let moving = false;
    for (let i = 0; i < TICKS; i++) {
      const [want, light, color] = aim(i, calm ? 0 : t, second);
      const step = (want - length[i]) * (calm ? 1 : 0.28);
      if (Math.abs(step) > 0.15) moving = true;
      length[i] += step;
      const a = (i / TICKS) * TURN - Math.PI / 2, x = Math.cos(a), y = Math.sin(a);
      paint.globalAlpha = Math.min(1, light);
      paint.strokeStyle = colors[mode === "error" ? "bad" : color];
      paint.beginPath();
      paint.moveTo(x * INNER, y * INNER);
      paint.lineTo(x * (INNER + length[i]), y * (INNER + length[i]));
      paint.stroke();
    }
    if (timer) {
      const left = Math.max(0, Math.min(1, (timer.to - Date.now()) / (timer.to - timer.from)));
      paint.lineWidth = 3.5;
      for (const [part, alpha] of [[1, 0.13], [left, 1]]) {
        paint.globalAlpha = alpha;
        paint.strokeStyle = colors[alpha === 1 ? "accent" : "text"];
        paint.beginPath();
        paint.arc(0, 0, INNER - 13, -Math.PI / 2, -Math.PI / 2 + TURN * part);
        paint.stroke();
      }
    }
    // В покое хватает десяти кадров в секунду: окно открыто весь день
    const lively = !calm && (moving || ["listening", "thinking", "speaking"].includes(mode));
    if (lively) frame = requestAnimationFrame(draw);
    else wait = setTimeout(() => { wait = 0; frame = requestAnimationFrame(draw); }, calm ? 1000 : 100);
  };
  const wake = () => { if (wait) { clearTimeout(wait); wait = 0; frame = requestAnimationFrame(draw); } };

  return {
    start() { frame = requestAnimationFrame(draw); },
    stop() { cancelAnimationFrame(frame); clearTimeout(wait); wait = 0; },
    level(value) { levels.unshift(value); levels.pop(); if (value > 0.04) wake(); },
    mode(name) { if (name !== mode) { mode = name; wake(); } },
    /** Обратный отсчёт: { from, to } в миллисекундах или null. */
    timer(span) { timer = span; wake(); },
    refresh() { readColors(); wake(); },
  };
}
