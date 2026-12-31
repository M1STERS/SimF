// The page's script, served as /script.js.
const char SCRIPT[] = R"js(
const at = (id) => document.getElementById(id);
const LOWEST = 5, HIGHEST = 35;
for (let t = LOWEST; t <= HIGHEST; t += 5) {
  const mark = document.createElement("span");
  mark.textContent = t;
  at("marks").append(mark);
}

let target = 21, touched = 0;
function showTarget(value) {
  target = value;
  at("target").value = value;
  at("targetIs").value = value.toFixed(1);
}
function show(s) {
  at("temperature").value = s.temperature.toFixed(1);
  const part = (s.temperature - LOWEST) / (HIGHEST - LOWEST);
  at("mercury").style.width = 100 * Math.min(1, Math.max(0, part)) + "%";
  at("said").textContent = s.heating ? "Heating" : s.temperature > s.target ? "Warm enough, the heater is off" : "The heater is off";
  // While the target is being moved, the board's answer to an earlier place does not move it back.
  if (Date.now() - touched > 700) showTarget(s.target);
}

async function ask(path, method = "GET") {
  const answer = await fetch(path, { method });
  if (!answer.ok) throw new Error(answer.status);
  return answer.json();
}
const silent = () => { at("said").textContent = "The board did not answer. Is the circuit running?"; };

// One request at a time: only the last place of the slider is asked for.
let busy = false, waiting = false;
async function setTarget(value) {
  touched = Date.now();
  showTarget(Math.min(HIGHEST, Math.max(LOWEST, value)));
  waiting = true;
  if (busy) return;
  busy = true;
  while (waiting) {
    waiting = false;
    try { show(await ask("target?degrees=" + target, "POST")); } catch { silent(); }
  }
  busy = false;
}
at("target").oninput = (e) => setTarget(+e.target.value);
at("colder").onclick = () => setTarget(target - 0.5);
at("warmer").onclick = () => setTarget(target + 0.5);

// ---- The chart: the last 120 seconds ----

const NS = "http://www.w3.org/2000/svg", chart = at("chart");
function add(kind, look, text) {
  const e = document.createElementNS(NS, kind);
  for (const [name, value] of Object.entries(look)) e.setAttribute(name, value);
  if (text !== undefined) e.textContent = text;
  chart.append(e);
}
const LEFT = 36, RIGHT = 630, TOP = 10, BOTTOM = 192, SECONDS = 120;
let values = [], pointer;
const x = (k) => RIGHT - (values.length - 1 - k) * (RIGHT - LEFT) / (SECONDS - 1);
function draw() {
  chart.replaceChildren();
  if (!values.length) return;
  const all = values.flatMap(([room, wanted]) => [room, wanted]);
  const low = Math.floor(Math.min(...all) - 1), high = Math.ceil(Math.max(...all) + 1);
  const y = (v) => BOTTOM - (v - low) * (BOTTOM - TOP) / (high - low);
  values.forEach(([, , heating], k) => {
    if (heating) add("rect", { class: "heat", x: x(k) - 2.5, y: TOP, width: 5, height: BOTTOM - TOP });
  });
  const step = Math.max(1, Math.ceil((high - low) / 5));
  for (let v = low; v <= high; v += step) {
    add("line", { class: "grid", x1: LEFT, x2: RIGHT, y1: y(v), y2: y(v) });
    add("text", { x: LEFT - 6, y: y(v) + 4, "text-anchor": "end" }, v);
  }
  add("text", { x: LEFT, y: 214 }, "2 min ago");
  add("text", { x: RIGHT, y: 214, "text-anchor": "end" }, "now");
  const line = (n) => values.map((v, k) => `${x(k).toFixed(1)},${y(v[n]).toFixed(1)}`).join(" ");
  add("polyline", { class: "wanted", points: line(1) });
  add("polyline", { points: line(0) });
  point();
}
function point() {
  chart.querySelectorAll(".at").forEach((e) => e.remove());
  at("chartAt").value = "";
  if (pointer === undefined || !values.length) return;
  const last = values.length - 1;
  const k = Math.min(last, Math.max(0, Math.round(last - (RIGHT - pointer) * (SECONDS - 1) / (RIGHT - LEFT))));
  add("line", { class: "at", x1: x(k), x2: x(k), y1: TOP, y2: BOTTOM });
  at("chartAt").value = `${last - k} s ago: ${values[k][0]} °C, target ${values[k][1]}`;
}
chart.onpointermove = (e) => {
  const box = chart.getBoundingClientRect();
  pointer = (e.clientX - box.left) * 640 / box.width;
  point();
};
chart.onpointerleave = () => { pointer = undefined; point(); };

let drawn = -1;
async function follow() {
  try {
    const s = await ask("state");
    show(s);
    if (s.measured !== drawn) {
      values = await ask("history");
      drawn = s.measured;
      draw();
    }
  } catch { silent(); }
  setTimeout(follow, 500);
}
follow();
)js";
