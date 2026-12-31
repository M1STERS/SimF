// The page's stylesheet, served as /style.css.
const char STYLE[] = R"css(
:root {
  color-scheme: light dark;
  --wall: #dfe7ea; --panel: #f7fafb; --ink: #1c2f3a; --quiet: #566b77; --rule: #c3d0d6;
  --line: #257de0; --lamp: transparent;
}
@media (prefers-color-scheme: dark) {
  :root { --wall: #14222b; --panel: #1d2f3a; --ink: #e6eef2; --quiet: #9fb2bd; --rule: #35505f; --line: #338ced; }
}
* { box-sizing: border-box; }
body { margin: 0; background: var(--wall); color: var(--ink); font: 1rem/1.45 "Trebuchet MS", "Gill Sans", sans-serif; }
main { max-width: 56rem; margin: auto; padding: 1.5rem; display: grid; gap: 1.5rem;
  grid-template-columns: repeat(auto-fit, minmax(min(20rem, 100%), 1fr)); }
p { margin: 0; }

/* The ring on the page is the ring of the room: 16 lights, in the colour it has. */
.room { display: grid; gap: 1rem; justify-items: center; align-content: center; }
.ring { position: relative; width: 18rem; height: 18rem; display: grid; place-content: center; text-align: center; }
.ring i { position: absolute; left: calc(50% - .7rem); top: calc(50% - .7rem); width: 1.4rem; height: 1.4rem;
  border-radius: 50%; border: 1px solid var(--rule); background: var(--lamp);
  transform: rotate(calc(var(--n) * 22.5deg)) translateY(-8.2rem); transition: background .3s; }
.ring.on i { border-color: transparent; box-shadow: 0 0 1.4rem var(--lamp); }
.now { font-size: 3.6rem; line-height: 1; }
.now span { font-size: 1.4rem; }
.air { margin-top: .5rem; color: var(--quiet); }
#said { min-height: 1.5rem; color: var(--quiet); }

.controls { background: var(--panel); border-radius: 1.25rem; padding: 1.25rem 1.5rem; display: grid; gap: 1.1rem; align-content: start; }
.controls label { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: .4rem; }
input { accent-color: var(--line); }
input[type=range] { width: 100%; }
input[type=color] { width: 4rem; height: 2.2rem; padding: .15rem; border: 1px solid var(--rule); border-radius: .5rem; background: none; }
input[role=switch] { appearance: none; width: 3.2rem; height: 1.8rem; margin: 0; border-radius: 1rem; background: var(--rule); cursor: pointer; transition: background .2s; }
input[role=switch]::after { content: ""; display: block; width: 1.4rem; height: 1.4rem; margin: .2rem; border-radius: 50%; background: #fff; transition: translate .2s; }
input[role=switch]:checked { background: var(--line); }
input[role=switch]:checked::after { translate: 1.4rem 0; }
:focus-visible { outline: 3px solid var(--line); outline-offset: 2px; }
.hint { color: var(--quiet); font-size: .9rem; }

figure { margin: 0; }
figcaption { display: flex; justify-content: space-between; margin-bottom: .3rem; }
figcaption output { color: var(--quiet); }
svg { display: block; width: 100%; touch-action: pan-y; }
svg text { fill: var(--quiet); font-size: 13px; }
svg .grid { stroke: var(--rule); }
svg .line { fill: none; stroke: var(--line); stroke-width: 2; stroke-linejoin: round; }
svg .at { stroke: var(--quiet); }
svg circle { fill: var(--line); stroke: var(--wall); stroke-width: 2; }
@media (prefers-reduced-motion: reduce) { * { transition: none !important; } }
)css";
