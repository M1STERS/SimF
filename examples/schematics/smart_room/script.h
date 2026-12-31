// The page's script, served as /script.js.
const char SCRIPT[] = R"js(
const at = (id) => document.getElementById(id);
const ring = at("ring");
for (let n = 0; n < 16; n++) {
  const light = document.createElement("i");
  light.style.setProperty("--n", n);
  ring.append(light);
}

let touched = 0;  // when a control was last moved: until its answer is here, the page does not move it back
function show(s) {
  at("temperature").value = s.temperature ?? "–";
  at("humidity").value = s.humidity ?? "–";
  at("lux").value = Math.round(s.lux);
  ring.classList.toggle("on", s.lamp);
  document.documentElement.style.setProperty(
    "--lamp", s.lamp ? `color-mix(in srgb, ${s.color} ${40 + 0.6 * s.level}%, transparent)` : "transparent");
  at("levelIs").value = s.level + " %";
  at("blindIs").value = s.blind === 0 ? "closed" : s.blind + " % open";
  if (Date.now() - touched < 700) return;
  at("lamp").checked = s.lamp;
  at("automatic").checked = s.automatic;
  at("color").value = s.color;
  at("level").value = s.level;
  at("blind").value = s.blind;
}

async function ask(path, method = "GET") {
  const answer = await fetch(path, { method });
  if (!answer.ok) throw new Error(answer.status);
  return answer.json();
}

// One request at a time: a slider that moves asks for its last place only.
let wanted = {}, busy = false;
async function send() {
  if (busy) return;
  busy = true;
  while (Object.keys(wanted).length) {
    const query = new URLSearchParams(wanted);
    wanted = {};
    try { show(await ask("set?" + query, "POST")); } catch { at("said").textContent = "The board did not answer. Is the circuit running?"; }
  }
  busy = false;
}
const change = (name, value) => { touched = Date.now(); wanted[name] = value; send(); };
for (const id of ["lamp", "automatic"]) at(id).onchange = (e) => change(id, e.target.checked ? 1 : 0);
for (const id of ["level", "blind"]) at(id).oninput = (e) => change(id, e.target.value);
at("color").oninput = (e) => change("color", e.target.value.slice(1));

// ---- The charts ----

const NS = "http://www.w3.org/2000/svg";
function add(svg, kind, look, text) {
  const e = document.createElementNS(NS, kind);
  for (const [name, value] of Object.entries(look)) e.setAttribute(name, value);
  if (text !== undefined) e.textContent = text;
  svg.append(e);
}
const LEFT = 40, RIGHT = 590, TOP = 12, BOTTOM = 122, PLACES = 60;
const charts = {};
function draw(name, values, every, least) {
  const svg = at(name + "Chart");
  const known = values.filter((v) => v !== null);
  if (!known.length) return;
  // Room round the values, and never less than `least` from top to bottom.
  let low = Math.min(...known), high = Math.max(...known);
  const more = Math.max(0, least - (high - low)) / 2;
  low = Math.floor(low - more); high = Math.ceil(high + more);
  if (name === "lux") low = Math.max(0, low);
  const x = (k) => RIGHT - (values.length - 1 - k) * (RIGHT - LEFT) / (PLACES - 1);
  const y = (v) => BOTTOM - (v - low) * (BOTTOM - TOP) / (high - low);
  charts[name] = { values, every, x, y };
  svg.replaceChildren();
  for (const v of [low, (low + high) / 2, high]) {
    add(svg, "line", { class: "grid", x1: LEFT, x2: RIGHT, y1: y(v), y2: y(v) });
    add(svg, "text", { x: LEFT - 6, y: y(v) + 4, "text-anchor": "end" }, +v.toFixed(1));
  }
  add(svg, "text", { x: LEFT, y: 143 }, PLACES * every + " s ago");
  add(svg, "text", { x: RIGHT, y: 143, "text-anchor": "end" }, "now");
  const points = values.map((v, k) => v === null ? "" : `${x(k).toFixed(1)},${y(v).toFixed(1)}`).filter(Boolean);
  add(svg, "polyline", { class: "line", points: points.join(" ") });
  add(svg, "circle", { cx: x(values.length - 1), cy: y(values.at(-1) ?? known.at(-1)), r: 5 });
  point(name);
}
// The value under the pointer.
const under = {};
function point(name) {
  const svg = at(name + "Chart"), chart = charts[name], place = under[name];
  svg.querySelectorAll(".at").forEach((e) => e.remove());
  at(name + "At").value = "";
  if (!chart || place === undefined) return;
  const last = chart.values.length - 1;
  const k = Math.min(last, Math.max(0, Math.round(last - (RIGHT - place) * (PLACES - 1) / (RIGHT - LEFT))));
  add(svg, "line", { class: "at", x1: chart.x(k), x2: chart.x(k), y1: TOP, y2: BOTTOM });
  at(name + "At").value = `${chart.values[k] ?? "–"}, ${(last - k) * chart.every} s ago`;
}
for (const name of ["temperature", "lux"]) {
  const svg = at(name + "Chart");
  svg.onpointermove = (e) => {
    const box = svg.getBoundingClientRect();
    under[name] = (e.clientX - box.left) * 600 / box.width;
    point(name);
  };
  svg.onpointerleave = () => { delete under[name]; point(name); };
}

let drawn = -1;
async function follow() {
  try {
    const s = await ask("state");
    show(s);
    at("said").textContent = s.automatic ? "The room looks after itself" : "You control the room";
    if (s.measured !== drawn) {
      const history = await ask("history");
      drawn = s.measured;
      draw("temperature", history.values.map((v) => v[0]), history.every, 4);
      draw("lux", history.values.map((v) => v[1]), history.every, 20);
    }
  } catch {
    at("said").textContent = "The board did not answer. Is the circuit running?";
  }
  setTimeout(follow, 500);
}
follow();
)js";
