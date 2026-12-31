// The page's stylesheet, served as /style.css.
const char STYLE[] = R"css(
:root {
  color-scheme: light dark;
  --page: #ffffff; --ink: #20242c; --quiet: #5d6573; --rule: #d9dde4; --glass: #eef0f4;
  --room: #257de0; --wanted: #f47230; --heat: #f4723026;
}
@media (prefers-color-scheme: dark) {
  :root { --page: #191919; --ink: #efefef; --quiet: #a3a3a3; --rule: #3a3a3a; --glass: #2a2a2a;
    --room: #338ced; --wanted: #e76624; --heat: #e766242e; }
}
* { box-sizing: border-box; }
body { margin: 0; background: var(--page); color: var(--ink); font: 1.05rem/1.4 "Segoe UI", "Helvetica Neue", sans-serif; }
main { max-width: 44rem; margin: auto; padding: 2rem 1.25rem; }
p { margin: 0; }
.now { font-size: clamp(3.5rem, 18vw, 7rem); font-weight: 200; line-height: 1; letter-spacing: -.03em; }
#said { margin: .5rem 0 2.5rem; color: var(--quiet); }

/* A thermometer lying down: the room fills it, and the target is the handle on it. */
.scale { position: relative; padding-top: 2.2rem; }
.scale label { position: absolute; top: 0; left: 0; }
.scale input { appearance: none; position: relative; display: block; width: 100%; height: 2.4rem; margin: 0;
  background: none; cursor: grab; }
.scale::before, .mercury { content: ""; position: absolute; top: 3rem; left: 0; height: .8rem; border-radius: .4rem; }
.scale::before { width: 100%; background: var(--glass); }
.mercury { width: 0; background: var(--room); transition: width .4s; }
.scale input::-webkit-slider-thumb { appearance: none; width: .6rem; height: 2.4rem; border: 0; border-radius: .3rem; background: var(--wanted); box-shadow: 0 0 0 3px var(--page); }
.scale input::-moz-range-thumb { width: .6rem; height: 2.4rem; border: 0; border-radius: .3rem; background: var(--wanted); box-shadow: 0 0 0 3px var(--page); }
.marks { display: flex; justify-content: space-between; margin: .2rem .3rem 0; color: var(--quiet); font-size: .85rem; }
.marks span { width: 0; display: flex; justify-content: center; }
.steps { display: grid; grid-template-columns: 1fr 1fr; gap: .75rem; margin: 1.5rem 0 2.5rem; }
button { font: inherit; padding: .8rem; border: 1px solid var(--rule); border-radius: .6rem; background: none; color: inherit; cursor: pointer; }
button:hover { background: var(--glass); }
:focus-visible { outline: 3px solid var(--room); outline-offset: 3px; }

figure { margin: 0; }
figcaption { display: flex; flex-wrap: wrap; gap: .3rem 1.2rem; margin-bottom: .4rem; }
figcaption output { margin-left: auto; color: var(--quiet); }
.key::before { content: ""; display: inline-block; width: 1.1rem; height: .2rem; margin-right: .4rem; vertical-align: middle; background: var(--room); }
.key.wanted::before { background: var(--wanted); }
.key.heat::before { height: .9rem; background: var(--heat); }
svg { display: block; width: 100%; touch-action: pan-y; }
svg text { fill: var(--quiet); font-size: 13px; }
svg .grid { stroke: var(--rule); }
svg .heat { fill: var(--heat); }
svg polyline { fill: none; stroke: var(--room); stroke-width: 2; stroke-linejoin: round; }
svg polyline.wanted { stroke: var(--wanted); }
svg .at { stroke: var(--quiet); }
@media (prefers-reduced-motion: reduce) { * { transition: none !important; } }
)css";
