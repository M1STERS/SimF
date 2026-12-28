//! The viewer in the window: the signal picker, the panes with their traces, axes and
//! legends, the cursors and their readout. It draws each trace from the per-column
//! extremes [`Table::extremes`](super::Table::extremes) gives, so a pane costs the same
//! however many points its traces have.

use eframe::egui::{
    self, Align2, Color32, FontId, Key, Modifiers, PointerButton, Pos2, Rect, RichText, Sense,
    Shape, Stroke, Ui, Vec2,
};

use simf_core::{Dataset, Tape};

use super::feed::Feed;
use super::load::{Lines, Plot, PlotKind, Run, Waves};
use super::scale::{self, Scale, Shared};
use super::store::{Edges, Table};
use crate::icons::{self, Icon};
use crate::said;
use crate::theme;

/// Traces one pane holds: one per colour, so a colour is never used twice in a pane.
pub const MAX_TRACES: usize = 8;

/// What an empty pane says beside a schematic: how to plot something.
pub const SHEET_HINT: &str = "Nothing plotted yet. Put a probe (P) on a wire or a pin, or \
    Alt+click one; or double-click a signal on the left.";

/// What an empty pane says otherwise (a netlist open as text, a waveform file).
pub const LIST_HINT: &str = "Nothing plotted yet: double-click a signal on the left.";

/// Room for the y labels on each side, and the x labels below the last pane.
const LEFT_MARGIN: f32 = 64.0;
const RIGHT_MARGIN: f32 = 64.0;
const BOTTOM_MARGIN: f32 = 20.0;

/// What the mouse and the keys do over a pane.
const KEYS: &str = "Wheel: zoom x; Ctrl+wheel: zoom y; drag: zoom box; right or middle drag: \
                    pan. Keys: 1 and 2 place the cursors, F fits, Backspace goes back, Delete \
                    removes the selected trace.";

/// The same for a narrow window.
const SHORT_KEYS: &str = "Wheel, drag: zoom; right drag: pan; 1, 2: cursors; F: fit";

/// Between a pane's legend and its plot, in points.
const LEGEND_GAP: f32 = 4.0;

/// The width of a trace's line in the legend, and of the button that removes it.
const SWATCH: f32 = 18.0;
const REMOVE: f32 = 20.0;

/// The height of a legend's row, in points.
const LEGEND_ROW: f32 = 24.0;

/// The labels under an x axis, from the left: one that has no room is left out.
struct XLabels<'a> {
    painter: &'a egui::Painter,
    font: FontId,
    color: Color32,
    top: f32,
    /// Where the room for the next begins, and where all of it ends.
    from: f32,
    to: f32,
}

impl XLabels<'_> {
    /// `text` under `x`, moved to the left if it would pass the end.
    fn add(&mut self, x: f32, text: String) {
        let text = self
            .painter
            .layout_no_wrap(text, self.font.clone(), self.color);
        let width = text.size().x;
        let left = (x - width / 2.0).min(self.to - width);
        // (Its tick is over it, wherever it was moved.)
        if left < self.from || left + width < x {
            return;
        }
        self.from = left + width + 6.0;
        self.painter
            .galley(Pos2::new(left, self.top), text, self.color);
    }
}

/// About how many labels a y axis `height` points high has.
fn y_ticks(height: f32) -> usize {
    (height / 36.0).max(2.0) as usize
}
/// How near (in points) the pointer must be to grab a cursor or pick a trace.
const NEAR: f32 = 6.0;

/// Run `r` of `n` of a trace: its colour, shading towards the text colour for the later
/// runs (an ordered family, as `.step` values usually are).
fn run_color(base: Color32, text: Color32, r: usize, n: usize) -> Color32 {
    if n <= 1 {
        base
    } else {
        base.lerp_to_gamma(text, 0.5 * r as f32 / (n - 1) as f32)
    }
}

/// A value for a label: dB and degrees as plain numbers, the rest with SI prefixes.
fn value_text(v: f64, unit: &str) -> String {
    match unit {
        "dB" => format!("{v:.3} dB"),
        "°" => format!("{v:.3}°"),
        _ => scale::engineering(v, unit),
    }
}

/// A segment cut to the box: its two ends, and whether the second was cut.
type Clipped = ((f64, f64), (f64, f64), bool);

/// Cuts the segment from `a` to `b` (fractions of the pane) to the box from −1 to 2
/// on both axes (Liang–Barsky): the part inside, and whether its end was cut.
fn clip(a: (f64, f64), b: (f64, f64)) -> Option<Clipped> {
    const LO: f64 = -1.0;
    const HI: f64 = 2.0;
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (p, q) in [
        (-dx, a.0 - LO),
        (dx, HI - a.0),
        (-dy, a.1 - LO),
        (dy, HI - a.1),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
            continue;
        }
        let r = q / p;
        if p < 0.0 {
            t0 = t0.max(r);
        } else {
            t1 = t1.min(r);
        }
        if t0 > t1 {
            return None;
        }
    }
    let at = |t: f64| (a.0 + t * dx, a.1 + t * dy);
    let cut_end = t1 < 1.0;
    Some((
        if t0 > 0.0 { at(t0) } else { a },
        if cut_end { at(t1) } else { b },
        cut_end,
    ))
}

/// The points to mark with a dot: all of them when they lie far apart (12 screen
/// points or more on average across `width`), so a sparse run shows where its samples
/// are; none otherwise.
fn dots(lines: &[Vec<Pos2>], width: f32) -> Vec<Pos2> {
    let points: usize = lines.iter().map(Vec::len).sum();
    if points > 1 && points as f32 * 12.0 <= width {
        lines.iter().flatten().copied().collect()
    } else {
        Vec::new()
    }
}

/// The unit of 1/Δx.
fn inverse_unit(unit: &str) -> String {
    match unit {
        "s" => "Hz".into(),
        "Hz" => "s".into(),
        "" => String::new(),
        u => format!("1/{u}"),
    }
}

/// One drawn line of a trace: a column of each run's table, on the axis of `unit`.
#[derive(Debug, Clone)]
struct Curve {
    column: usize,
    unit: String,
    dashed: bool,
}

/// A signal shown in a pane, in colour `slot`.
#[derive(Debug, Clone, PartialEq)]
struct Trace {
    signal: usize,
    slot: usize,
}

/// A y axis of a pane: the left one, and a right one for a second unit.
#[derive(Debug, Clone, PartialEq)]
struct Axis {
    unit: String,
    scale: Scale,
}

#[derive(Debug, Clone, PartialEq)]
struct Pane {
    traces: Vec<Trace>,
    axes: Vec<Axis>,
    /// The y axes follow what is visible (until the user zooms or pans them).
    auto_y: bool,
    /// How the right axis shares the left one's lines, if it does. A zoom or a pan moves
    /// both axes by the same share of the pane, which keeps it true.
    shared: Option<Shared>,
}

impl Default for Pane {
    fn default() -> Self {
        Self {
            traces: Vec::new(),
            axes: Vec::new(),
            auto_y: true,
            shared: None,
        }
    }
}

/// A view to go back to.
#[derive(Debug, Clone, PartialEq)]
struct Saved {
    x: Scale,
    panes: Vec<(Vec<(String, Scale)>, bool)>,
}

/// A cursor: a vertical line at `x`, reading the trace of `signal` in `pane`, run `run`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cursor {
    pane: usize,
    signal: usize,
    run: usize,
    x: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    /// A zoom box from this corner, in this pane.
    Zoom { pane: usize, start: Pos2 },
    /// Moving cursor 0 or 1.
    Cursor(usize),
    /// Panning this pane.
    Pan { pane: usize },
}

/// The waveform viewer: the plots of one file or simulation, and how they are shown.
#[derive(Debug)]
pub struct Viewer {
    waves: Waves,
    plot: usize,
    panes: Vec<Pane>,
    active: usize,
    x: Scale,
    history: Vec<Saved>,
    cursors: [Option<Cursor>; 2],
    selected: Option<(usize, usize)>,
    shown_runs: Vec<bool>,
    filter: String,
    picked: Option<usize>,
    drag: Option<Drag>,
    /// The time of the last wheel zoom, so one turn of the wheel is one step back.
    last_wheel: f64,
    rect: Option<Rect>,
    plot_rects: Vec<Rect>,
    /// How high each pane's legend is, all its rows.
    legend_heights: Vec<f32>,
    message: Option<String>,
    /// Showing the newest stretch of x as points are pushed (a live run).
    follow: Option<Follow>,
    /// The width followed, kept when a zoom or pan ends the following, for Follow.
    follow_width: Option<f64>,
    /// Whether points have been pushed: the legend shows each trace's newest value.
    live: bool,
    /// Points given by [`Viewer::feed`] that are not in the plot yet.
    feed: Feed,
    /// The parts the run names by their netlist names, as they are shown (`XLED1`,
    /// `LED1`): the viewer labels `I(XLED1:a)` as `I(LED1:a)`.
    names: Vec<(String, String)>,
    /// What an empty pane says ([`SHEET_HINT`] or [`LIST_HINT`]).
    hint: &'static str,
}

/// The newest `width` of x shown; `shown` is the x scale last set so, which the user
/// changing (a zoom, a pan) ends the following.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Follow {
    width: f64,
    shown: Scale,
}

impl Viewer {
    /// A viewer of `waves`, showing its first plot that has an axis, with one empty pane.
    pub fn new(waves: Waves) -> Self {
        let plot = waves
            .plots
            .iter()
            .position(|p| p.kind != PlotKind::OperatingPoint && !p.runs.is_empty())
            .unwrap_or(0);
        let mut viewer = Self {
            waves,
            plot,
            panes: vec![Pane::default()],
            active: 0,
            x: Scale::linear(0.0, 1.0),
            history: Vec::new(),
            cursors: [None, None],
            selected: None,
            shown_runs: Vec::new(),
            filter: String::new(),
            picked: None,
            drag: None,
            last_wheel: f64::NEG_INFINITY,
            rect: None,
            plot_rects: Vec::new(),
            legend_heights: Vec::new(),
            message: None,
            follow: None,
            follow_width: None,
            live: false,
            feed: Feed::default(),
            names: Vec::new(),
            hint: LIST_HINT,
        };
        viewer.select_plot(plot);
        viewer
    }

    /// Shows `waves` (a new run's results) in place of what it showed, keeping the
    /// panes and the traces whose signals its plot of the same kind has: running again
    /// after an edit keeps `V(out)` on the screen. The view fits the new plot.
    pub fn replace_waves(&mut self, waves: Waves) {
        let kind = self.plot().kind;
        let panes: Vec<Vec<String>> = (0..self.panes.len()).map(|p| self.trace_names(p)).collect();
        let mut next = Viewer::new(waves);
        next.names = std::mem::take(&mut self.names);
        next.hint = self.hint;
        if let Some(i) = next
            .waves
            .plots
            .iter()
            .position(|p| p.kind == kind && !p.runs.is_empty())
            && i != next.plot
        {
            next.select_plot(i);
        }
        for (p, names) in panes.iter().enumerate() {
            if p > 0 {
                next.add_pane();
            }
            for name in names {
                // A signal the new plot does not have is left out.
                let _ = next.add(name);
            }
        }
        next.active = 0;
        next.message = None;
        *self = next;
    }

    /// From now on shows the newest `width` of x (all of it while there is less), as
    /// points are pushed, until the user zooms or pans x; panes whose y follows what is
    /// visible keep following.
    pub fn follow(&mut self, width: f64) {
        if width > 0.0 && width.is_finite() {
            self.follow_width = Some(width);
            self.follow = Some(Follow {
                width,
                shown: self.x,
            });
            self.follow_now();
        }
    }

    /// Whether the view follows the newest points.
    pub fn is_following(&self) -> bool {
        self.follow.is_some_and(|f| f.shown == self.x)
    }

    /// Stops following the newest points (the view stays where it is).
    pub fn stop_following(&mut self) {
        self.follow = None;
    }

    /// Adds a live run's next points to the plot shown (see [`Waves::push`]), and moves
    /// the view on if it follows them.
    pub fn push(&mut self, more: &Dataset) -> Result<(), String> {
        self.settle()?;
        self.protect_shown();
        self.waves.push(more)?;
        self.pushed();
        Ok(())
    }

    /// As [`push`](Viewer::push), but without ever keeping the caller, who is drawing the
    /// window, waiting: when the plot holds too many points, another thread thins them. The
    /// plot stays as it is meanwhile, and the points come into it a little later, at a call
    /// of [`catch_up`](Viewer::catch_up).
    pub fn feed(&mut self, more: impl IntoIterator<Item = Tape>) -> Result<(), String> {
        let signals = self.waves.plots.first().map(|plot| &plot.signals[..]);
        for more in more {
            self.feed.push(more, signals.unwrap_or(&[]));
        }
        self.catch_up()
    }

    /// Brings the points of [`feed`](Viewer::feed) that wait into the plot, if they can come
    /// now. To be called every frame while there may be some.
    pub fn catch_up(&mut self) -> Result<(), String> {
        self.bring(false)
    }

    /// Brings them in, waiting for the thread that thins the points if there is one.
    pub fn settle(&mut self) -> Result<(), String> {
        self.bring(true)
    }

    /// Sets the points the first plot keeps of each signal, which it cannot make again (for
    /// tests: a live run keeps many).
    #[cfg(test)]
    pub(crate) fn set_budget(&mut self, each: usize) {
        let all = super::load::LIVE_POINTS;
        self.waves.plots[0].runs[0].set_limits(super::load::Limits {
            all,
            each,
            tapes: 0,
        });
    }

    /// Whether points wait, or are being thinned.
    pub fn is_busy(&self) -> bool {
        self.feed.is_busy()
    }

    /// As [`catch_up`](Viewer::catch_up), after the run: gives back the memory only a run
    /// needs once no points wait.
    pub fn wind_down(&mut self) -> Result<(), String> {
        let result = self.bring(false);
        if !self.feed.is_busy() {
            self.feed.free();
        }
        result
    }

    /// Whether so many points wait that no more should be given for now.
    pub fn is_full(&self) -> bool {
        self.feed.is_full()
    }

    fn bring(&mut self, wait: bool) -> Result<(), String> {
        if !self.feed.is_busy() {
            return Ok(());
        }
        self.protect_shown();
        let Some(plot) = self.waves.plots.first_mut() else {
            self.feed.drop_all();
            return Err("no plot to add points to".into());
        };
        self.feed.settle(plot, wait)?;
        self.pushed();
        Ok(())
    }

    /// What is on the screen keeps its points when the table is thinned.
    fn protect_shown(&mut self) {
        let (lo, hi) = (self.x.lo.min(self.x.hi), self.x.lo.max(self.x.hi));
        for run in self.waves.plots.iter_mut().flat_map(|plot| &mut plot.runs) {
            for table in run.tables_mut() {
                table.protect(Some((lo, hi)));
            }
        }
    }

    /// The view after points came into the plot.
    fn pushed(&mut self) {
        self.live = true;
        if self.is_following() {
            self.follow_now();
        } else {
            self.follow = None;
        }
    }

    fn follow_now(&mut self) {
        let Some(mut follow) = self.follow else {
            return;
        };
        if let Some((first, last)) = self.plot().x_range() {
            let lo = first.max(last - follow.width);
            let hi = if lo < last { last } else { lo + follow.width };
            self.x = Scale::linear(lo, hi);
            for p in 0..self.panes.len() {
                if self.panes[p].auto_y {
                    self.autoscale_pane(p);
                }
            }
        }
        follow.shown = self.x;
        self.follow = Some(follow);
    }

    /// The newest value of the signal `name` (in any case) in the plot shown: its last
    /// point in its last run, the first column (dB for an AC signal).
    pub fn newest(&self, name: &str) -> Option<f64> {
        let plot = self.plot();
        let (column, _) = plot.columns(plot.signal(name)?);
        let (table, column) = plot.runs.last()?.table_of(column);
        table.y(column).last().copied()
    }

    /// The waves shown.
    pub fn waves(&self) -> &Waves {
        &self.waves
    }

    /// The plot shown.
    pub fn plot(&self) -> &Plot {
        &self.waves.plots[self.plot]
    }

    /// Where the viewer was on the screen in the last frame.
    pub fn rect(&self) -> Option<Rect> {
        self.rect
    }

    /// Where pane `p`'s plot area was in the last frame.
    pub fn plot_rect(&self, p: usize) -> Option<Rect> {
        self.plot_rects.get(p).copied()
    }

    /// The scale of pane `p`'s y axis `a` (0 on the left, 1 on the right).
    pub fn y_scale(&self, p: usize, a: usize) -> Option<Scale> {
        Some(self.panes.get(p)?.axes.get(a)?.scale)
    }

    /// Shows plot `index` of the file, in one empty pane, all of it.
    pub fn select_plot(&mut self, index: usize) {
        self.plot = index.min(self.waves.plots.len().saturating_sub(1));
        self.panes = vec![Pane::default()];
        self.active = 0;
        self.cursors = [None, None];
        self.selected = None;
        self.history.clear();
        self.picked = None;
        self.shown_runs = vec![true; self.waves.plots.get(self.plot).map_or(0, |p| p.runs.len())];
        self.fit();
        self.history.clear();
    }

    /// The number of panes.
    pub fn pane_count(&self) -> usize {
        self.panes.len()
    }

    /// The pane new traces go to.
    pub fn active_pane(&self) -> usize {
        self.active
    }

    /// Labels the signals of the parts in `names` (netlist name, shown name, as
    /// [`crate::run::sheet::renamed_parts`] gives them) by their shown names.
    pub fn name_parts(&mut self, names: Vec<(String, String)>) {
        self.names = names;
    }

    /// Sets what an empty pane says: [`SHEET_HINT`] beside a schematic, else
    /// [`LIST_HINT`].
    pub fn set_hint(&mut self, hint: &'static str) {
        self.hint = hint;
    }

    /// How the viewer labels signal `name`: `I(LED1:a)` for `I(XLED1:a)`.
    pub fn label(&self, name: &str) -> String {
        crate::run::sheet::shown_name_in(name, &self.names)
    }

    /// The labels of the traces of pane `p`, as its legend shows them.
    pub fn trace_labels(&self, p: usize) -> Vec<String> {
        self.trace_names(p).iter().map(|n| self.label(n)).collect()
    }

    /// The names of the traces of pane `p`.
    pub fn trace_names(&self, p: usize) -> Vec<String> {
        self.panes[p]
            .traces
            .iter()
            .map(|t| self.plot().signals[t.signal].name.clone())
            .collect()
    }

    /// The units of pane `p`'s y axes, left first.
    pub fn pane_units(&self, p: usize) -> Vec<String> {
        self.panes[p].axes.iter().map(|a| a.unit.clone()).collect()
    }

    /// The x axis shown.
    pub fn x_scale(&self) -> Scale {
        self.x
    }

    /// The y axes of pane `p`.
    pub fn y_scales(&self, p: usize) -> Vec<Scale> {
        self.panes[p].axes.iter().map(|a| a.scale).collect()
    }

    /// The last thing the viewer has to say (a trace that went elsewhere, a refusal).
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    fn curves(&self, signal: usize) -> Vec<Curve> {
        let plot = self.plot();
        match plot.kind {
            PlotKind::Ac => vec![
                Curve {
                    column: 2 * signal,
                    unit: "dB".into(),
                    dashed: false,
                },
                Curve {
                    column: 2 * signal + 1,
                    unit: "°".into(),
                    dashed: true,
                },
            ],
            _ => vec![Curve {
                column: signal,
                unit: plot.signals[signal].unit.clone(),
                dashed: false,
            }],
        }
    }

    /// The units pane `p` would have with `signal` added, or `None` past two.
    fn units_with(&self, p: usize, signal: usize) -> Option<Vec<String>> {
        let mut units = self.pane_units(p);
        for c in self.curves(signal) {
            if !units.contains(&c.unit) {
                units.push(c.unit);
            }
        }
        (units.len() <= 2).then_some(units)
    }

    /// Adds the signal named `name` (any case) to the active pane.
    pub fn add(&mut self, name: &str) -> Result<usize, String> {
        let s = self
            .plot()
            .signal(name)
            .ok_or_else(|| format!("no signal `{name}` in this plot"))?;
        Ok(self.add_signal(s))
    }

    /// Adds signal `s` to the active pane, or to a new pane when the active one is full
    /// or would need a third unit. Returns the pane.
    pub fn add_signal(&mut self, s: usize) -> usize {
        if self.plot().kind == PlotKind::OperatingPoint {
            return self.active;
        }
        if self.plot().runs.is_empty() {
            let why = self.plot().problem.as_deref().unwrap_or("no points");
            self.message = Some(format!("this plot has nothing to draw: {why}"));
            return self.active;
        }
        let name = self.plot().signals[s].name.clone();
        if self.panes[self.active].traces.iter().any(|t| t.signal == s) {
            self.message = Some(format!("{} is already in this pane", self.label(&name)));
            return self.active;
        }
        let target = if self.panes[self.active].traces.len() >= MAX_TRACES {
            self.message = Some(format!(
                "a pane holds {MAX_TRACES} traces at most: {name} went to a new pane"
            ));
            None
        } else if self.units_with(self.active, s).is_none() {
            self.message = Some(format!(
                "a pane shows two units at most: {name} went to a new pane"
            ));
            None
        } else {
            self.message = None;
            Some(self.active)
        };
        let p = target.unwrap_or_else(|| {
            self.panes.push(Pane::default());
            self.panes.len() - 1
        });
        let used: Vec<usize> = self.panes[p].traces.iter().map(|t| t.slot).collect();
        let slot = (0..MAX_TRACES).find(|i| !used.contains(i)).unwrap_or(0);
        self.panes[p].traces.push(Trace { signal: s, slot });
        let units = self.units_with(p, s).expect("checked");
        for unit in units {
            if !self.panes[p].axes.iter().any(|a| a.unit == unit) {
                self.panes[p].axes.push(Axis {
                    unit,
                    scale: Scale::linear(0.0, 1.0),
                });
            }
        }
        self.autoscale_pane(p);
        self.active = p;
        p
    }

    /// Removes trace `t` of pane `p` (and the cursors reading it).
    pub fn remove_trace(&mut self, p: usize, t: usize) {
        let Some(trace) = self
            .panes
            .get(p)
            .and_then(|pane| pane.traces.get(t))
            .cloned()
        else {
            return;
        };
        self.panes[p].traces.remove(t);
        for c in &mut self.cursors {
            if c.is_some_and(|c| c.pane == p && c.signal == trace.signal) {
                *c = None;
            }
        }
        self.selected = None;
        // Drop the axes no trace uses any more.
        let used: Vec<String> = self.panes[p]
            .traces
            .iter()
            .flat_map(|t| self.curves(t.signal))
            .map(|c| c.unit)
            .collect();
        self.panes[p].axes.retain(|a| used.contains(&a.unit));
    }

    /// Removes the selected trace, if any.
    pub fn remove_selected(&mut self) {
        if let Some((p, t)) = self.selected {
            self.remove_trace(p, t);
        }
    }

    /// Selects trace `t` of pane `p` (and makes the pane the active one).
    pub fn select_trace(&mut self, p: usize, t: usize) {
        if self.panes.get(p).is_some_and(|pane| t < pane.traces.len()) {
            self.selected = Some((p, t));
            self.active = p;
        }
    }

    /// Adds an empty pane below the others and makes it the active one.
    pub fn add_pane(&mut self) {
        self.panes.push(Pane::default());
        self.active = self.panes.len() - 1;
    }

    /// Removes pane `p`, unless it is the only one.
    pub fn remove_pane(&mut self, p: usize) {
        if self.panes.len() <= 1 || p >= self.panes.len() {
            return;
        }
        self.panes.remove(p);
        for c in &mut self.cursors {
            match c {
                Some(cursor) if cursor.pane == p => *c = None,
                Some(cursor) if cursor.pane > p => cursor.pane -= 1,
                _ => {}
            }
        }
        self.selected = None;
        if self.active > p {
            self.active -= 1;
        }
        self.active = self.active.min(self.panes.len() - 1);
        self.history.clear();
    }

    /// Moves trace `t` of pane `from` to pane `to` (if it fits there).
    pub fn move_trace(&mut self, from: usize, t: usize, to: usize) {
        if from == to || to >= self.panes.len() {
            return;
        }
        let Some(trace) = self.panes.get(from).and_then(|p| p.traces.get(t)).cloned() else {
            return;
        };
        let full = self.panes[to].traces.len() >= MAX_TRACES
            || self.panes[to]
                .traces
                .iter()
                .any(|x| x.signal == trace.signal)
            || self.units_with(to, trace.signal).is_none();
        if full {
            self.message = Some("that pane has no room for this trace".into());
            return;
        }
        self.remove_trace(from, t);
        self.active = to;
        self.add_signal(trace.signal);
    }

    /// Shows or hides run `r` of a stepped plot.
    pub fn show_run(&mut self, r: usize, shown: bool) {
        if let Some(s) = self.shown_runs.get_mut(r) {
            *s = shown;
        }
    }

    /// Whether run `r` is shown.
    pub fn is_run_shown(&self, r: usize) -> bool {
        self.shown_runs.get(r).copied().unwrap_or(false)
    }

    fn save(&self) -> Saved {
        Saved {
            x: self.x,
            panes: self
                .panes
                .iter()
                .map(|p| {
                    let scales = p.axes.iter().map(|a| (a.unit.clone(), a.scale)).collect();
                    (scales, p.auto_y)
                })
                .collect(),
        }
    }

    fn remember(&mut self) {
        let saved = self.save();
        self.keep(saved);
    }

    fn keep(&mut self, saved: Saved) {
        if self.history.last() != Some(&saved) {
            self.history.push(saved);
            if self.history.len() > 50 {
                self.history.remove(0);
            }
        }
    }

    /// Does `change`, remembering the view before it only if the view changed.
    fn changing(&mut self, change: impl FnOnce(&mut Self)) {
        let before = self.save();
        change(self);
        if self.save() != before {
            self.keep(before);
        }
    }

    /// Goes back to the view before the last zoom, pan or fit. Each axis gets back the
    /// scale of its unit; a pane added since keeps its own.
    pub fn back(&mut self) {
        let Some(saved) = self.history.pop() else {
            return;
        };
        self.x = saved.x;
        for (pane, (scales, auto)) in self.panes.iter_mut().zip(saved.panes) {
            for (unit, s) in scales {
                if let Some(axis) = pane.axes.iter_mut().find(|a| a.unit == unit) {
                    axis.scale = s;
                }
            }
            pane.auto_y = auto;
        }
    }

    /// Shows everything: the whole x range, each pane's y fitted to it.
    pub fn fit(&mut self) {
        self.changing(Self::fit_now);
    }

    fn fit_now(&mut self) {
        let plot = &self.waves.plots[self.plot];
        let (lo, hi) = plot.x_range().unwrap_or((0.0, 1.0));
        let (lo, hi) = if lo < hi {
            (lo, hi)
        } else {
            scale::padded(lo, hi, false, None)
        };
        self.x = Scale {
            lo,
            hi,
            log: plot.log_axis && Scale::can_be_log(lo, hi),
        };
        for p in 0..self.panes.len() {
            self.panes[p].auto_y = true;
            self.autoscale_pane(p);
        }
    }

    /// Fits each pane's y axes to what is visible, and keeps them fitted.
    pub fn autoscale_y(&mut self) {
        self.changing(|v| {
            for p in 0..v.panes.len() {
                v.panes[p].auto_y = true;
                v.autoscale_pane(p);
            }
        });
    }

    /// Shows x from `lo` to `hi`.
    pub fn set_x(&mut self, lo: f64, hi: f64) {
        if lo < hi {
            self.changing(|v| {
                v.x.lo = lo;
                v.x.hi = hi;
                if v.x.log && !Scale::can_be_log(lo, hi) {
                    v.x.log = false;
                }
            });
        }
    }

    /// Switches the x axis between linear and logarithmic (logarithmic only for values
    /// above 0).
    pub fn set_log_x(&mut self, log: bool) {
        if !log || Scale::can_be_log(self.x.lo, self.x.hi) {
            self.x.log = log;
        } else if let Some((lo, hi)) = self.plot().x_range()
            && Scale::can_be_log(lo, hi)
        {
            self.x = Scale { lo, hi, log: true };
        }
    }

    /// Switches y axis `a` of pane `p` between linear and logarithmic. A range that
    /// reaches 0 or below is fitted again (logarithmic only if the values allow).
    pub fn set_log_y(&mut self, p: usize, a: usize, log: bool) {
        let Some(pane) = self.panes.get_mut(p) else {
            return;
        };
        let Some(s) = pane.axes.get_mut(a) else {
            return;
        };
        let s = &mut s.scale;
        // Its values are at other places now: the next autoscale shares the lines again,
        // if it can.
        pane.shared = None;
        if !log || Scale::can_be_log(s.lo, s.hi) {
            s.log = log;
        } else {
            s.log = true;
            self.panes[p].auto_y = true;
            self.autoscale_pane(p);
        }
    }

    fn autoscale_pane(&mut self, p: usize) {
        let mut ranges: Vec<(f64, f64)> =
            vec![(f64::INFINITY, f64::NEG_INFINITY); self.panes[p].axes.len()];
        // The largest value of each axis's traces, in view or not.
        let mut sizes = vec![0.0f64; ranges.len()];
        let plot = &self.waves.plots[self.plot];
        for trace in &self.panes[p].traces {
            for curve in self.curves(trace.signal) {
                let Some(a) = self.panes[p].axes.iter().position(|x| x.unit == curve.unit) else {
                    continue;
                };
                for (r, run) in plot.runs.iter().enumerate() {
                    if !self.shown_runs.get(r).copied().unwrap_or(true) {
                        continue;
                    }
                    let (table, column) = run.table_of(curve.column);
                    if let Some(whole) = table
                        .x_range()
                        .and_then(|(from, to)| table.extremes(column, from, to))
                    {
                        for v in [whole.min, whole.max] {
                            if v.is_finite() {
                                sizes[a] = sizes[a].max(v.abs());
                            }
                        }
                    }
                    if let Some(e) = run.extremes(curve.column, self.x.lo, self.x.hi) {
                        for v in [e.min, e.max] {
                            if v.is_finite() {
                                ranges[a].0 = ranges[a].0.min(v);
                                ranges[a].1 = ranges[a].1.max(v);
                            }
                        }
                    }
                }
            }
        }
        for ((axis, (lo, hi)), size) in self.panes[p].axes.iter_mut().zip(ranges).zip(sizes) {
            // Nothing of it in view: the scale stays as it was (linear, if it cannot
            // be logarithmic).
            if lo > hi {
                axis.scale.log &= Scale::can_be_log(axis.scale.lo, axis.scale.hi);
                continue;
            }
            let log = axis.scale.log && lo > 0.0;
            let (lo, hi) = scale::padded(lo, hi, log, Some(size));
            axis.scale = Scale { lo, hi, log };
        }
        // The right axis on the left one's grid lines, where that does not squash it.
        let height = self.plot_rects.get(p).map_or(200.0, |r| r.height());
        let pane = &mut self.panes[p];
        let mut shared = None;
        if let [left, right] = pane.axes.as_mut_slice()
            && !left.scale.log
            && !right.scale.log
        {
            let step = scale::nice_step(left.scale.hi - left.scale.lo, y_ticks(height));
            let Scale { lo, hi, .. } = right.scale;
            shared = Shared::kept_or_new(pane.shared, lo, hi, &left.scale, step);
            if let Some(shared) = shared {
                let (lo, hi) = shared.ends(&left.scale);
                right.scale = Scale::linear(lo, hi);
            }
        }
        pane.shared = shared;
    }

    // -----------------------------------------------------------------------------
    // Cursors
    // -----------------------------------------------------------------------------

    /// Puts cursor `k` (0 or 1) at `x` on the selected trace, or the active pane's
    /// first, on its first shown run.
    pub fn set_cursor(&mut self, k: usize, x: f64) -> bool {
        let (p, t) = match self.selected {
            Some(sel) => sel,
            None if !self.panes[self.active].traces.is_empty() => (self.active, 0),
            None => return false,
        };
        let run = self.shown_runs.iter().position(|&s| s).unwrap_or(0);
        self.place_cursor(k, p, self.panes[p].traces[t].signal, run, x)
    }

    fn place_cursor(&mut self, k: usize, pane: usize, signal: usize, run: usize, x: f64) -> bool {
        let Some((lo, hi)) = self.plot().runs.get(run).and_then(Run::x_range) else {
            return false;
        };
        self.cursors[k] = Some(Cursor {
            pane,
            signal,
            run,
            x: x.clamp(lo, hi),
        });
        true
    }

    /// Where cursor `k` is, if placed.
    pub fn cursor_x(&self, k: usize) -> Option<f64> {
        self.cursors[k].map(|c| c.x)
    }

    /// The values a cursor reads: one per curve of its trace, with the unit.
    fn cursor_values(&self, c: &Cursor) -> Vec<(f64, String)> {
        let run = &self.plot().runs[c.run];
        self.curves(c.signal)
            .into_iter()
            .filter_map(|curve| {
                let lines = run.lines(curve.column, c.x, c.x);
                let (table, column) = lines.table();
                Some((table.value_entering(column, c.x)?, curve.unit))
            })
            .collect()
    }

    /// The cursors' readout, a line each, and a line of differences when both are
    /// placed.
    pub fn readout(&self) -> Vec<String> {
        let plot = self.plot();
        let x_unit = plot.axis.unit.as_str();
        let mut lines = Vec::new();
        let mut values = Vec::new();
        for (k, c) in self.cursors.iter().enumerate() {
            let Some(c) = c else {
                values.push(None);
                continue;
            };
            let name = self.label(&plot.signals[c.signal].name);
            let shown = &plot.runs[c.run];
            let run = &shown.label;
            let run = if run.is_empty() {
                String::new()
            } else {
                format!(" ({run})")
            };
            let v = self.cursor_values(c);
            let ys: Vec<String> = self
                .curves(c.signal)
                .iter()
                .filter_map(|curve| reading(shown, curve, c.x))
                .collect();
            lines.push(format!(
                "Cursor {}: {name}{run} at {} = {}",
                k + 1,
                value_text(c.x, x_unit),
                ys.join(", ")
            ));
            // No differences from a value that is no longer known.
            let merged = |curve: &Curve| {
                let lines = shown.lines(curve.column, c.x, c.x);
                let (table, column) = lines.table();
                table.merged_range(column, c.x)
            };
            let known = !self
                .curves(c.signal)
                .iter()
                .any(|c| merged(c).is_some_and(|[min, max]| min < max));
            let v = if known { v } else { Vec::new() };
            values.push(Some((c.x, v, c.signal)));
        }
        if let [Some((x1, v1, _)), Some((x2, v2, _))] = &values[..] {
            let dx = x2 - x1;
            let mut parts = vec![format!("Δx = {}", value_text(dx, x_unit))];
            if dx != 0.0 {
                parts.push(format!(
                    "1/Δx = {}",
                    value_text(1.0 / dx, &inverse_unit(x_unit))
                ));
            }
            let mut differences = Vec::new();
            let mut slopes = Vec::new();
            for ((y1, u1), (y2, u2)) in v1.iter().zip(v2) {
                if u1 != u2 {
                    continue;
                }
                let dy = y2 - y1;
                differences.push(value_text(dy, u1));
                if dx != 0.0 && u1 != "dB" && u1 != "°" {
                    let slope_unit = if x_unit.is_empty() {
                        u1.clone()
                    } else {
                        format!("{u1}/{x_unit}")
                    };
                    slopes.push(format!("Δy/Δx = {}", value_text(dy / dx, &slope_unit)));
                }
            }
            if !differences.is_empty() {
                parts.push(format!("Δy = {}", differences.join(", ")));
            }
            parts.extend(slopes);
            lines.push(parts.join("   "));
        }
        lines
    }

    // -----------------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------------

    /// Draws the viewer in `ui` and handles its pointer and keys.
    pub fn show(&mut self, ui: &mut Ui) {
        self.rect = Some(ui.max_rect());
        if self.waves.plots.is_empty() {
            ui.label("The file has no plots.");
            return;
        }
        egui::Panel::left("wave picker")
            .resizable(true)
            .default_size(200.0)
            .show(ui, |ui| self.picker(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            if self.plot().kind == PlotKind::OperatingPoint {
                self.point_table(ui);
            } else {
                self.panes_ui(ui);
            }
        });
    }

    /// Keys for the viewer, while the pointer is over it.
    pub fn keys(&mut self, ctx: &egui::Context) {
        if ctx.text_edit_focused() {
            return;
        }
        let pressed = |key: Key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        if pressed(Key::F) {
            self.fit();
        }
        if pressed(Key::Backspace) {
            self.back();
        }
        if pressed(Key::Delete) {
            self.remove_selected();
        }
        for (k, key) in [(0, Key::Num1), (1, Key::Num2)] {
            if pressed(key)
                && let Some(pointer) = ctx.pointer_hover_pos()
                && let Some(p) = self.plot_rects.iter().position(|r| r.contains(pointer))
            {
                let rect = self.plot_rects[p];
                let x = self
                    .x
                    .value(f64::from((pointer.x - rect.left()) / rect.width()));
                self.cursor_at_pane(k, p, x);
            }
        }
    }

    /// Cursor `k` at `x` in pane `p` (a key over it): on the selected trace if it is
    /// in that pane, otherwise the pane's first.
    fn cursor_at_pane(&mut self, k: usize, p: usize, x: f64) -> bool {
        if self.panes[p].traces.is_empty() {
            return false;
        }
        if self.selected.is_none_or(|(sp, _)| sp != p) {
            self.selected = Some((p, 0));
        }
        self.active = p;
        self.set_cursor(k, x)
    }

    fn picker(&mut self, ui: &mut Ui) {
        ui.strong(&self.waves.source);
        if self.waves.plots.len() > 1 {
            let mut chosen = self.plot;
            egui::ComboBox::from_label("Plot")
                .selected_text(self.plot().name.clone())
                .show_ui(ui, |ui| {
                    for (i, p) in self.waves.plots.iter().enumerate() {
                        ui.selectable_value(&mut chosen, i, &p.name);
                    }
                });
            if chosen != self.plot {
                self.select_plot(chosen);
            }
        } else {
            ui.label(self.plot().name.clone());
        }
        if let Some(problem) = &self.plot().problem {
            ui.colored_label(ui.visuals().error_fg_color, problem.clone());
        }
        let runs = self.plot().runs.len();
        if self.plot().kind != PlotKind::OperatingPoint && runs > 1 {
            egui::CollapsingHeader::new(format!("{runs} runs"))
                .id_salt("runs")
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("run list")
                        .max_height(120.0)
                        .show(ui, |ui| {
                            for r in 0..runs {
                                let label = self.plot().runs[r].label.clone();
                                let mut shown = self.is_run_shown(r);
                                if ui.checkbox(&mut shown, label).changed() {
                                    self.show_run(r, shown);
                                }
                            }
                        });
                });
        }
        if self.plot().kind == PlotKind::OperatingPoint {
            return;
        }
        ui.separator();
        let filter = ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .hint_text("filter signals")
                .desired_width(f32::INFINITY),
        );
        let matches: Vec<usize> = {
            let needle = self.filter.to_lowercase();
            self.plot()
                .signals
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    self.label(&s.name).to_lowercase().contains(&needle)
                        || s.name.to_lowercase().contains(&needle)
                })
                .map(|(i, _)| i)
                .collect()
        };
        if filter.lost_focus()
            && ui.input(|i| i.key_pressed(Key::Enter))
            && let Some(s) = self
                .picked
                .filter(|s| matches.contains(s))
                .or(matches.first().copied())
        {
            self.add_signal(s);
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.picked.is_some(), egui::Button::new("Add"))
                .on_hover_text("add the chosen signal to the active pane")
                .clicked()
                && let Some(s) = self.picked
            {
                self.add_signal(s);
            }
            if ui.button("Add pane").clicked() {
                self.add_pane();
            }
        });
        ui.horizontal(|ui| {
            if let Some(width) = self.follow_width {
                let mut following = self.is_following();
                if ui
                    .checkbox(&mut following, "Follow")
                    .on_hover_text("show the newest points as they come (a zoom or pan stops it)")
                    .changed()
                {
                    if following {
                        self.follow(width);
                    } else {
                        self.stop_following();
                    }
                }
            }
            if ui
                .button("Fit")
                .on_hover_text("show everything (F)")
                .clicked()
            {
                self.fit();
            }
            if ui
                .button("Autoscale y")
                .on_hover_text("fit each pane's y to what is visible")
                .clicked()
            {
                self.autoscale_y();
            }
            if ui
                .add_enabled(!self.history.is_empty(), egui::Button::new("Back"))
                .on_hover_text("the view before (Backspace)")
                .clicked()
            {
                self.back();
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("signal list")
            // No taller than its room: its last names are reached in a small window too.
            .min_scrolled_height(0.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for s in matches {
                    let info = &self.plot().signals[s];
                    let unit = if info.unit.is_empty() {
                        String::new()
                    } else {
                        format!(" [{}]", info.unit)
                    };
                    let response = ui
                        .selectable_label(self.picked == Some(s), self.label(&info.name))
                        .on_hover_text(format!(
                            "{}{unit}\ndouble click: add to the active pane",
                            self.label(&info.name)
                        ));
                    if response.clicked() {
                        self.picked = Some(s);
                    }
                    if response.double_clicked() {
                        self.add_signal(s);
                    }
                }
            });
    }

    /// An operating point: its values, a column per point.
    fn point_table(&mut self, ui: &mut Ui) {
        let plot = self.plot().clone();
        egui::ScrollArea::both().show(ui, |ui| {
            egui::Grid::new("operating point")
                .striped(true)
                .show(ui, |ui| {
                    ui.strong("signal");
                    for run in &plot.runs {
                        ui.strong(if run.label.is_empty() {
                            "value"
                        } else {
                            &run.label
                        });
                    }
                    ui.end_row();
                    for (s, info) in plot.signals.iter().enumerate() {
                        ui.label(self.label(&info.name));
                        for run in &plot.runs {
                            let (table, column) = run.table_of(s);
                            ui.monospace(value_text(table.y(column)[0], &info.unit));
                        }
                        ui.end_row();
                    }
                });
        });
    }

    fn panes_ui(&mut self, ui: &mut Ui) {
        // The readout and messages at the bottom.
        egui::Panel::bottom("wave readout").show(ui, |ui| {
            let lines = self.readout();
            if lines.is_empty() {
                // All of it where there is room, else the short one; both whole.
                let font = egui::TextStyle::Body.resolve(ui.style());
                let fits = |text: &str| {
                    let ink = ui.visuals().text_color();
                    let text = ui.painter().layout_no_wrap(text.into(), font.clone(), ink);
                    text.size().x <= ui.available_width()
                };
                let keys = [KEYS, SHORT_KEYS].into_iter().find(|k| fits(k));
                ui.add(
                    egui::Label::new(RichText::new(keys.unwrap_or(SHORT_KEYS)).weak()).truncate(),
                )
                .on_hover_text(KEYS);
            }
            for line in lines {
                ui.add(egui::Label::new(RichText::new(line).monospace()).extend());
            }
            if let Some(m) = &self.message {
                let font = egui::TextStyle::Body.resolve(ui.style());
                ui.label(said::job(m, &font, ui.visuals().warn_fg_color));
            }
        });
        let available = ui.available_rect_before_wrap();
        let n = self.panes.len();
        let pane_height = ((available.height() - BOTTOM_MARGIN) / n as f32).max(40.0);
        self.plot_rects.clear();
        self.legend_heights.resize(n, 0.0);
        let mut top = available.top();
        for p in 0..n {
            // As high as its names took the last time, but not most of the pane.
            let one = ui.spacing().interact_size.y.max(LEGEND_ROW);
            let legend_height = self.legend_heights[p].min(pane_height * 0.4).max(one);
            let legend = Rect::from_min_size(
                Pos2::new(available.left() + LEFT_MARGIN, top),
                Vec2::new(
                    available.width() - LEFT_MARGIN - RIGHT_MARGIN,
                    legend_height,
                ),
            );
            let plot_rect = Rect::from_min_max(
                Pos2::new(
                    available.left() + LEFT_MARGIN,
                    top + legend_height + LEGEND_GAP,
                ),
                Pos2::new(available.right() - RIGHT_MARGIN, top + pane_height - 4.0),
            );
            self.plot_rects.push(plot_rect);
            let height = self.legend(ui, p, legend);
            if (height - self.legend_heights[p]).abs() > 0.5 {
                self.legend_heights[p] = height;
                ui.ctx().request_discard("the legend's rows");
            }
            self.pane(ui, p, plot_rect, p + 1 == n);
            top += pane_height;
        }
        for p in 0..self.panes.len() {
            if self.panes[p].auto_y {
                let ends = |pane: &Pane| -> Vec<(f64, f64)> {
                    let scales = pane.axes.iter().map(|a| a.scale);
                    scales.map(|s| (s.lo, s.hi)).collect()
                };
                let before = ends(&self.panes[p]);
                self.autoscale_pane(p);
                // Another height, other lines: drawn as they are now.
                if ends(&self.panes[p]) != before {
                    ui.ctx().request_repaint();
                }
            }
        }
        ui.advance_cursor_after_rect(available);
    }

    /// Pane `p`'s traces by name, in as many rows as they need: how high those are.
    fn legend(&mut self, ui: &mut Ui, p: usize, rect: Rect) -> f32 {
        let colors = theme::of(ui.ctx()).traces;
        let text = ui.visuals().text_color();
        let mut remove = None;
        let mut select = None;
        let active = p == self.active;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        child.shrink_clip_rect(rect);
        // (The names are dragged to other panes: the wheel scrolls.)
        let scroll = egui::ScrollArea::vertical()
            .id_salt(("legend", p))
            .max_height(rect.height())
            .min_scrolled_height(0.0)
            .scroll_source(egui::scroll_area::ScrollSource::MOUSE_WHEEL);
        let shown = scroll.show(&mut child, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(4.0, 2.0);
                if self.panes.len() > 1
                    && ui
                        .selectable_label(active, format!("pane {}", p + 1))
                        .on_hover_text("new traces go to the active pane")
                        .clicked()
                {
                    self.active = p;
                }
                for (t, trace) in self.panes[p].traces.iter().enumerate() {
                    let color = colors[trace.slot];
                    let info = &self.waves.plots[self.plot].signals[trace.signal];
                    let name = info.name.clone();
                    let plain = self.label(&name);
                    // A live run's newest value beside the name.
                    let shown = match self.newest(&name).filter(|_| self.live) {
                        Some(v) => format!("{plain} = {}", value_text(v, &info.unit)),
                        None => plain.clone(),
                    };
                    // The line, the name and the button go to the next row together.
                    let font = egui::TextStyle::Button.resolve(ui.style());
                    let long = |words: String| {
                        let words = ui.painter().layout_no_wrap(words, font.clone(), text);
                        words.size().x
                    };
                    // A live value has the room of a long one, so that no name moves when
                    // the value changes.
                    let room = if self.live {
                        long(format!("{plain} = {}", value_text(-888.888e-3, &info.unit)))
                    } else {
                        0.0
                    };
                    let taken = long(shown.clone());
                    let spare = (room - taken).max(0.0);
                    let padding = 2.0 * ui.spacing().button_padding.x;
                    let whole = SWATCH + taken + spare + padding + REMOVE + 2.0 * 4.0;
                    let begun = ui.cursor().left() > rect.left() + 1.0;
                    if begun && ui.available_size_before_wrap().x < whole {
                        ui.end_row();
                    }
                    let (swatch, _) =
                        ui.allocate_exact_size(Vec2::new(SWATCH, 12.0), Sense::hover());
                    ui.painter().line_segment(
                        [swatch.left_center(), swatch.right_center()],
                        Stroke::new(3.0, color),
                    );
                    let selected = self.selected == Some((p, t));
                    let id = ui.scope_id().with(("trace", p, t));
                    let response = ui
                        .dnd_drag_source(id, (p, t), |ui| {
                            let name = RichText::new(&shown).color(text);
                            let name = egui::Button::selectable(selected, name);
                            ui.add(name.wrap_mode(egui::TextWrapMode::Extend))
                        })
                        .inner;
                    if response.clicked() {
                        select = Some(t);
                    }
                    ui.add_space(spare);
                    if icons::tiny(ui, Icon::Close, &format!("Remove {plain}")).clicked() {
                        remove = Some(t);
                    }
                    ui.add_space(8.0);
                }
            });
        });
        if let Some(t) = select {
            self.select_trace(p, t);
        }
        if let Some(t) = remove {
            self.remove_trace(p, t);
        }
        shown.content_size.y
    }

    /// The screen position of `(x, y)` in `rect` on the y axis `axis`.
    fn screen(&self, rect: Rect, axis: &Scale, x: f64, y: f64) -> Option<Pos2> {
        let fx = self.x.fraction(x);
        let fy = axis.fraction(y);
        if !(fx.is_finite() && fy.is_finite()) {
            return None;
        }
        // Far outside: clamp, so the tessellator never sees enormous numbers.
        let sx = rect.left() + (fx as f32).clamp(-4.0, 5.0) * rect.width();
        let sy = rect.bottom() - (fy as f32).clamp(-4.0, 5.0) * rect.height();
        Some(Pos2::new(sx, sy))
    }

    /// Whether a run is drawn by columns: it has more points in view than `pixels`
    /// columns can show one by one, or some were merged as a live run's table was
    /// thinned, and lines between those would show a shape that was never there.
    fn dense(&self, table: &Table, pixels: usize) -> bool {
        let (lo, hi) = (self.x.lo.min(self.x.hi), self.x.lo.max(self.x.hi));
        table.indices(lo, hi).len() > 2 * pixels || table.has_merged(lo, hi)
    }

    /// Whether a signal has two points in a row with the same value in view.
    fn rests(&self, table: &Table, column: usize) -> bool {
        let (lo, hi) = (self.x.lo.min(self.x.hi), self.x.lo.max(self.x.hi));
        let inside = table.indices(lo, hi);
        let end = (inside.end + 1).min(table.len());
        let y = &table.y(column)[inside.start.saturating_sub(1).min(end)..end];
        y.windows(2).any(|w| w[0].to_bits() == w[1].to_bits())
    }

    /// The edges of `pixels` columns across the view, for [`Table::edges`].
    fn column_edges(&self, pixels: usize) -> Vec<f64> {
        (0..=pixels)
            .map(|c| self.x.value(c as f64 / pixels as f64))
            .collect()
    }

    /// The points of one curve of one run in view, as lines: the points themselves (one
    /// more on each side, so the line runs to the edges). A point without a place
    /// (−∞ dB, ≤ 0 on a log axis) breaks the line.
    ///
    /// Each segment is cut (in f64, as fractions of the pane) to a box one pane wider
    /// on every side: a point far outside never moves the visible part of the line.
    fn polyline(&self, rect: Rect, axis: &Scale, table: &Table, column: usize) -> Vec<Vec<Pos2>> {
        let (lo, hi) = (self.x.lo.min(self.x.hi), self.x.lo.max(self.x.hi));
        let inside = table.indices(lo, hi);
        let start = inside.start.saturating_sub(1);
        let end = (inside.end + 1).min(table.len());
        let x = table.x();
        let y = table.y(column);
        let place = |i: usize| {
            let f = (self.x.fraction(x[i]), axis.fraction(y[i]));
            (f.0.is_finite() && f.1.is_finite()).then_some(f)
        };
        let on_screen = |(fx, fy): (f64, f64)| {
            Pos2::new(
                rect.left() + fx as f32 * rect.width(),
                rect.bottom() - fy as f32 * rect.height(),
            )
        };
        if table.len() == 1 {
            // One point: a dot, if it is near the view.
            return place(0)
                .and_then(|p| clip(p, p))
                .map(|(p, ..)| vec![vec![on_screen(p)]])
                .unwrap_or_default();
        }
        let mut lines: Vec<Vec<Pos2>> = Vec::new();
        // Whether the last line ends at the previous point.
        let mut open = false;
        let mut previous = None;
        for i in start..end {
            let here = place(i);
            open = match (previous, here) {
                (Some(a), Some(b)) => match clip(a, b) {
                    Some((p, q, cut_end)) => {
                        // An open line ends inside the box, so this segment starts
                        // there, uncut: it goes on from it.
                        if !open {
                            lines.push(vec![on_screen(p)]);
                        }
                        lines.last_mut().expect("pushed").push(on_screen(q));
                        !cut_end
                    }
                    None => false,
                },
                _ => false,
            };
            previous = here;
        }
        lines
    }

    /// One curve of one dense run, a vertical band per pixel column (x, top, bottom in
    /// screen points): from the column's lowest to its highest value, the line's values
    /// at the column's edges included, so the bands join up. The GPU draws them as one
    /// mesh of rectangles: no tessellation, four vertices each.
    fn bands(
        &self,
        rect: Rect,
        axis: &Scale,
        table: &Table,
        column: usize,
        edges: &Edges,
    ) -> Vec<[f32; 3]> {
        let pixels = edges.columns();
        let step = rect.width() / pixels as f32;
        // Infinities (0 in dB, 0 on a log axis) to the far edge; NaN nowhere.
        let to_y = |v: f64| {
            let f = axis.fraction(v);
            (!f.is_nan()).then(|| rect.bottom() - (f as f32).clamp(-4.0, 5.0) * rect.height())
        };
        let mut bands = Vec::with_capacity(pixels);
        for c in 0..pixels {
            // The column's extremes include the line's values at both its edges, so
            // each band meets the one before: the line has no gaps.
            let Some(e) = table.column(column, edges, c) else {
                continue;
            };
            if let (Some(top), Some(bottom)) = (to_y(e.max), to_y(e.min)) {
                let x = rect.left() + (c as f32 + 0.5) * step;
                bands.push([x, top, bottom]);
            }
        }
        bands
    }

    fn pane(&mut self, ui: &mut Ui, p: usize, rect: Rect, last: bool) {
        let visuals = ui.visuals().clone();
        let text = visuals.text_color();
        let weak = visuals.weak_text_color();
        let grid = weak.gamma_multiply(0.25);
        let id = ui.scope_id().with(("wave pane", p));
        let response = ui.interact(rect, id, Sense::click_and_drag());
        let painter =
            ui.painter_at(rect.expand2(Vec2::new(RIGHT_MARGIN + LEFT_MARGIN, BOTTOM_MARGIN)));
        let clip = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, visuals.extreme_bg_color);
        let active_border = if p == self.active && self.panes.len() > 1 {
            visuals.selection.stroke.color
        } else {
            weak.gamma_multiply(0.5)
        };
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, active_border),
            egui::StrokeKind::Inside,
        );
        let font = FontId::proportional(11.0);
        let plot = self.waves.plots[self.plot].clone_header();

        // The x axis's name in the lower right corner, and its labels up to there.
        let mut labels = XLabels {
            painter: &painter,
            font: font.clone(),
            color: weak,
            top: rect.bottom() + 3.0,
            from: rect.left() - LEFT_MARGIN,
            to: rect.right() + RIGHT_MARGIN,
        };
        if last {
            let name = painter.layout_no_wrap(plot.axis.name.clone(), font.clone(), weak);
            let right = rect.right() + RIGHT_MARGIN - 4.0;
            let at = (right - name.size().x).min(rect.right() + 8.0);
            labels.to = at - 8.0;
            painter.galley(Pos2::new(at, labels.top), name, weak);
        }

        // x grid, and its labels under the last pane.
        let largest_x = self.x.lo.abs().max(self.x.hi.abs());
        let log_ticks = if self.x.log {
            scale::log_ticks(self.x.lo, self.x.hi)
        } else {
            Vec::new()
        };
        if !log_ticks.is_empty() {
            for t in &log_ticks {
                let sx = rect.left() + self.x.fraction(t.value) as f32 * rect.width();
                let color = if t.major {
                    grid
                } else {
                    grid.gamma_multiply(0.5)
                };
                painter.line_segment(
                    [Pos2::new(sx, rect.top()), Pos2::new(sx, rect.bottom())],
                    Stroke::new(1.0, color),
                );
                if last && t.major {
                    labels.add(sx, scale::engineering(t.value, &plot.axis.unit));
                }
            }
        } else {
            let count = (rect.width() / 110.0).max(2.0) as usize;
            let (lo, hi) = (self.x.lo.min(self.x.hi), self.x.lo.max(self.x.hi));
            // (On a log axis spanning less than two decades too: ticks evenly in value.)
            let (ticks, step) = scale::linear_ticks(lo, hi, count);
            for v in ticks {
                let sx = rect.left() + self.x.fraction(v) as f32 * rect.width();
                if !sx.is_finite() || sx < rect.left() - 1.0 || sx > rect.right() + 1.0 {
                    continue;
                }
                painter.line_segment(
                    [Pos2::new(sx, rect.top()), Pos2::new(sx, rect.bottom())],
                    Stroke::new(1.0, grid),
                );
                if last {
                    labels.add(sx, scale::tick_label(v, step, largest_x, &plot.axis.unit));
                }
            }
        }
        // y grid from the left axis, labels on both sides.
        let axes: Vec<Axis> = self.panes[p].axes.clone();
        for (a, axis) in axes.iter().enumerate() {
            let count = y_ticks(rect.height());
            let s = axis.scale;
            let (lo, hi) = (s.lo.min(s.hi), s.lo.max(s.hi));
            let decibel_like = axis.unit == "dB" || axis.unit == "°";
            let largest = if decibel_like {
                1.0
            } else {
                lo.abs().max(hi.abs())
            };
            let (ticks, step) = scale::linear_ticks(lo, hi, count);
            let left = a == 0;
            // The right axis has its labels at the left one's lines, if it shares them.
            let shared = axes[0].scale;
            let shares = !left && self.panes[p].shared.is_some();
            let ticks: Vec<(f64, String)> = if shares {
                let (ticks, step) = scale::linear_ticks(shared.lo, shared.hi, count);
                let step = step * (hi - lo) / (shared.hi - shared.lo).abs();
                ticks
                    .into_iter()
                    .map(|v| s.value(shared.fraction(v)))
                    .map(|v| (v, scale::tick_label(v, step, largest, &axis.unit)))
                    .collect()
            } else if s.log && !scale::log_ticks(lo, hi).is_empty() {
                scale::log_ticks(lo, hi)
                    .into_iter()
                    .filter(|t| t.major)
                    .map(|t| (t.value, scale::engineering(t.value, &axis.unit)))
                    .collect()
            } else {
                ticks
                    .into_iter()
                    .map(|v| (v, scale::tick_label(v, step, largest, &axis.unit)))
                    .collect()
            };
            for (v, label) in ticks {
                let sy = rect.bottom() - s.fraction(v) as f32 * rect.height();
                if !sy.is_finite() || sy < rect.top() - 1.0 || sy > rect.bottom() + 1.0 {
                    continue;
                }
                if left {
                    painter.line_segment(
                        [Pos2::new(rect.left(), sy), Pos2::new(rect.right(), sy)],
                        Stroke::new(1.0, grid),
                    );
                    painter.text(
                        Pos2::new(rect.left() - 4.0, sy),
                        Align2::RIGHT_CENTER,
                        label,
                        font.clone(),
                        weak,
                    );
                } else {
                    painter.line_segment(
                        [
                            Pos2::new(rect.right(), sy),
                            Pos2::new(rect.right() + 4.0, sy),
                        ],
                        Stroke::new(1.0, weak),
                    );
                    painter.text(
                        Pos2::new(rect.right() + 6.0, sy),
                        Align2::LEFT_CENTER,
                        label,
                        font.clone(),
                        weak,
                    );
                }
            }
        }

        // The traces.
        let colors = theme::of(ui.ctx()).traces;
        let pixels = ((rect.width() * ui.ctx().pixels_per_point()).ceil() as usize).max(1);
        let runs = plot.runs;
        let shown: Vec<usize> = (0..runs).filter(|&r| self.is_run_shown(r)).collect();
        let traces = self.panes[p].traces.clone();
        let mut shapes = Vec::new();
        let mut mesh = egui::Mesh::default();
        let (lo, hi) = (self.x.lo.min(self.x.hi), self.x.lo.max(self.x.hi));
        for &r in &shown {
            let run = &self.waves.plots[self.plot].runs[r];
            // Dense tables: where the column edges fall, found once for all the traces of a
            // table.
            let mut known: Vec<(&Table, Option<Edges>)> = Vec::new();
            for (t, trace) in traces.iter().enumerate() {
                let base = colors[trace.slot];
                let width = if self.selected == Some((p, t)) {
                    3.0
                } else {
                    2.0
                };
                let color = run_color(base, text, r, runs);
                for curve in self.curves(trace.signal) {
                    let Some(axis) = axes.iter().find(|a| a.unit == curve.unit) else {
                        continue;
                    };
                    let lines = run.lines(curve.column, lo, hi);
                    let (table, column) = lines.table();
                    let find = || {
                        let dense = self.dense(table, pixels);
                        dense.then(|| table.edges(&self.column_edges(pixels)))
                    };
                    let own;
                    let edges = if let Lines::Kept(table, _) = lines {
                        let place = known.iter().position(|(t, _)| std::ptr::eq(*t, table));
                        let place = place.unwrap_or_else(|| {
                            known.push((table, find()));
                            known.len() - 1
                        });
                        &known[place].1
                    } else {
                        own = find();
                        &own
                    };
                    if let Some(edges) = edges {
                        for [x, top, bottom] in self.bands(rect, &axis.scale, table, column, edges)
                        {
                            // Dashed: every other 5 points left out.
                            if curve.dashed && ((x - rect.left()) / 5.0) as i64 % 2 == 1 {
                                continue;
                            }
                            let half = width / 2.0;
                            let band = Rect::from_min_max(
                                Pos2::new(x - half, top - half),
                                Pos2::new(x + half, bottom + half),
                            );
                            mesh.add_colored_rect(band, color);
                        }
                        continue;
                    }
                    let stroke = Stroke::new(width, color);
                    let lines = self.polyline(rect, &axis.scale, table, column);
                    // (Of a stretch where a signal keeps its value, a live run has only the
                    // ends: they do not show where its points were.)
                    if !(run.is_live() && self.rests(table, column)) {
                        for p in dots(&lines, rect.width()) {
                            shapes.push(Shape::circle_filled(p, width + 1.0, color));
                        }
                    }
                    for line in lines {
                        if line.len() == 1 {
                            shapes.push(Shape::circle_filled(line[0], 4.0, color));
                        } else if curve.dashed {
                            shapes.extend(Shape::dashed_line(&line, stroke, 6.0, 4.0));
                        } else {
                            shapes.push(Shape::line(line, stroke));
                        }
                    }
                }
            }
        }
        if !mesh.is_empty() {
            shapes.push(Shape::mesh(mesh));
        }
        clip.extend(shapes);

        // The cursors: a line through every pane, a mark on their trace in theirs.
        for (k, c) in self.cursors.iter().enumerate() {
            let Some(c) = c else {
                continue;
            };
            let sx = rect.left() + self.x.fraction(c.x) as f32 * rect.width();
            if !sx.is_finite() {
                continue;
            }
            let stroke = Stroke::new(1.0, text.gamma_multiply(0.8));
            clip.extend(Shape::dashed_line(
                &[Pos2::new(sx, rect.top()), Pos2::new(sx, rect.bottom())],
                stroke,
                4.0,
                3.0,
            ));
            clip.text(
                Pos2::new(sx + 3.0, rect.top() + 2.0),
                Align2::LEFT_TOP,
                format!("{}", k + 1),
                font.clone(),
                text,
            );
            if c.pane == p {
                let run = &self.waves.plots[self.plot].runs[c.run];
                for curve in self.curves(c.signal) {
                    let lines = run.lines(curve.column, c.x, c.x);
                    let (table, column) = lines.table();
                    if let Some(axis) = axes.iter().find(|a| a.unit == curve.unit)
                        && let Some(y) = table.value_entering(column, c.x)
                        && let Some(pos) = self.screen(rect, &axis.scale, c.x, y)
                    {
                        clip.circle_stroke(pos, 5.0, Stroke::new(2.0, text));
                    }
                }
            }
        }

        // Zoom box while dragging.
        if let Some(Drag::Zoom { pane, start }) = self.drag
            && pane == p
            && let Some(now) = response.interact_pointer_pos()
        {
            let r = Rect::from_two_pos(start, now);
            clip.rect_filled(r, 0.0, visuals.selection.bg_fill.gamma_multiply(0.25));
            clip.rect_stroke(
                r,
                0.0,
                Stroke::new(1.0, visuals.selection.stroke.color),
                egui::StrokeKind::Inside,
            );
        }

        self.pane_input(ui, p, rect, &response);
        self.hover(ui, p, rect, &response);

        response.context_menu(|ui| {
            if ui.button("Autoscale y").clicked() {
                self.autoscale_y();
                ui.close();
            }
            if ui.button("Fit everything (F)").clicked() {
                self.fit();
                ui.close();
            }
            let mut log_x = self.x.log;
            if ui.checkbox(&mut log_x, "Logarithmic x").changed() {
                self.set_log_x(log_x);
                ui.close();
            }
            for a in 0..self.panes[p].axes.len() {
                let side = if a == 0 { "left" } else { "right" };
                let unit = self.panes[p].axes[a].unit.clone();
                let mut log = self.panes[p].axes[a].scale.log;
                if ui
                    .checkbox(&mut log, format!("Logarithmic y ({side}, {unit})"))
                    .changed()
                {
                    self.set_log_y(p, a, log);
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Add pane").clicked() {
                self.add_pane();
                ui.close();
            }
            if ui
                .add_enabled(self.panes.len() > 1, egui::Button::new("Remove this pane"))
                .clicked()
            {
                self.remove_pane(p);
                ui.close();
            }
        });

        // A legend name dropped here moves its trace to this pane.
        if let Some(payload) = response.dnd_release_payload::<(usize, usize)>() {
            let (from, t) = *payload;
            self.move_trace(from, t, p);
        }

        // An empty pane says how to plot something, rather than stay blank.
        if p < self.panes.len() && self.panes[p].traces.is_empty() {
            let size = Vec2::new((rect.width() - 32.0).max(80.0), rect.height().min(80.0));
            ui.put(
                Rect::from_center_size(rect.center(), size),
                egui::Label::new(RichText::new(self.hint).color(weak)).wrap(),
            );
        }
    }

    fn pane_input(&mut self, ui: &Ui, p: usize, rect: Rect, response: &egui::Response) {
        let fraction_x = |pos: Pos2| f64::from((pos.x - rect.left()) / rect.width());
        let fraction_y = |pos: Pos2| f64::from((rect.bottom() - pos.y) / rect.height());

        // Wheel: zoom x about the pointer; Ctrl+wheel (egui's zoom): zoom y.
        if let Some(pointer) = response.hover_pos() {
            let (scroll, zoom, time) =
                ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta(), i.time));
            if (zoom - 1.0).abs() > 1e-4 {
                if time - self.last_wheel > 0.5 {
                    self.remember();
                }
                self.last_wheel = time;
                self.panes[p].auto_y = false;
                for axis in &mut self.panes[p].axes {
                    axis.scale.zoom(fraction_y(pointer), f64::from(zoom));
                }
            } else if scroll.abs() > 0.0 {
                if time - self.last_wheel > 0.5 {
                    self.remember();
                }
                self.last_wheel = time;
                self.x
                    .zoom(fraction_x(pointer), f64::from((scroll / 400.0).exp()));
            }
        }

        // A left drag: a zoom box, or a cursor moved.
        // From where the button went down: by the time egui calls it a drag, the
        // pointer has moved on.
        if response.drag_started_by(PointerButton::Primary)
            && let Some(start) = ui
                .input(|i| i.pointer.press_origin())
                .or(response.interact_pointer_pos())
        {
            let near = (0..2).find(|&k| {
                self.cursors[k].is_some_and(|c| {
                    let sx = rect.left() + self.x.fraction(c.x) as f32 * rect.width();
                    (sx - start.x).abs() <= NEAR
                })
            });
            self.drag = Some(match near {
                Some(k) => Drag::Cursor(k),
                None => Drag::Zoom { pane: p, start },
            });
        }
        if response.drag_started_by(PointerButton::Secondary)
            || response.drag_started_by(PointerButton::Middle)
        {
            self.remember();
            self.drag = Some(Drag::Pan { pane: p });
        }
        match self.drag {
            Some(Drag::Cursor(k)) if response.dragged_by(PointerButton::Primary) => {
                if let Some(pos) = response.interact_pointer_pos()
                    && let Some(c) = self.cursors[k]
                {
                    let x = self.x.value(fraction_x(pos));
                    self.place_cursor(k, c.pane, c.signal, c.run, x);
                }
            }
            Some(Drag::Pan { pane }) if pane == p => {
                let d = response.drag_delta();
                if d != Vec2::ZERO {
                    self.x.pan(-f64::from(d.x / rect.width()));
                    self.panes[p].auto_y = false;
                    for axis in &mut self.panes[p].axes {
                        axis.scale.pan(f64::from(d.y / rect.height()));
                    }
                }
            }
            _ => {}
        }
        if response.drag_stopped() {
            if let Some(Drag::Zoom { pane, start }) = self.drag
                && pane == p
                && let Some(end) = ui
                    .input(|i| i.pointer.latest_pos())
                    .or(response.interact_pointer_pos())
            {
                let r = Rect::from_two_pos(start, end);
                if r.width() > 5.0 {
                    self.remember();
                    let (a, b) = (
                        self.x.value(fraction_x(r.left_top())),
                        self.x.value(fraction_x(r.right_top())),
                    );
                    self.x.lo = a;
                    self.x.hi = b;
                    if r.height() > 5.0 {
                        self.panes[p].auto_y = false;
                        let (fa, fb) = (fraction_y(r.left_bottom()), fraction_y(r.left_top()));
                        for axis in &mut self.panes[p].axes {
                            let (lo, hi) = (axis.scale.value(fa), axis.scale.value(fb));
                            axis.scale.lo = lo;
                            axis.scale.hi = hi;
                        }
                    }
                }
            }
            self.drag = None;
        }

        // A click: picks the trace under the pointer, or none.
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            self.active = p;
            self.selected = self.nearest(p, rect, pos).map(|(t, _)| (p, t));
        }
    }

    /// The trace (and run) whose line passes nearest to `pos` in pane `p`, within
    /// [`NEAR`] points.
    fn nearest(&self, p: usize, rect: Rect, pos: Pos2) -> Option<(usize, usize)> {
        let half = f64::from(NEAR / rect.width());
        let f = f64::from((pos.x - rect.left()) / rect.width());
        let (a, b) = (self.x.value(f - half), self.x.value(f + half));
        let (a, b) = (a.min(b), a.max(b));
        let mut best: Option<(f32, usize, usize)> = None;
        for (t, trace) in self.panes[p].traces.iter().enumerate() {
            for curve in self.curves(trace.signal) {
                let Some(axis) = self.panes[p].axes.iter().find(|x| x.unit == curve.unit) else {
                    continue;
                };
                for (r, run) in self.plot().runs.iter().enumerate() {
                    if !self.is_run_shown(r) {
                        continue;
                    }
                    let Some(e) = run.extremes(curve.column, a, b) else {
                        continue;
                    };
                    let to_y =
                        |v: f64| rect.bottom() - axis.scale.fraction(v) as f32 * rect.height();
                    let (top, bottom) = (to_y(e.max), to_y(e.min));
                    let d = if pos.y < top {
                        top - pos.y
                    } else if pos.y > bottom {
                        pos.y - bottom
                    } else {
                        0.0
                    };
                    if d.is_finite() && d <= NEAR && best.is_none_or(|(bd, _, _)| d < bd) {
                        best = Some((d, t, r));
                    }
                }
            }
        }
        best.map(|(_, t, r)| (t, r))
    }

    /// The crosshair, and a tooltip with the values of the pane's traces at the
    /// pointer (naming the run nearest to it, for a stepped plot).
    fn hover(&self, ui: &Ui, p: usize, rect: Rect, response: &egui::Response) {
        let Some(pos) = response.hover_pos() else {
            return;
        };
        if self.drag.is_some() || self.panes[p].traces.is_empty() || self.plot().runs.is_empty() {
            return;
        }
        let weak = ui.visuals().weak_text_color();
        ui.painter_at(rect).line_segment(
            [
                Pos2::new(pos.x, rect.top()),
                Pos2::new(pos.x, rect.bottom()),
            ],
            Stroke::new(1.0, weak.gamma_multiply(0.5)),
        );
        let plot = self.plot();
        let x = self
            .x
            .value(f64::from((pos.x - rect.left()) / rect.width()));
        let nearest = self.nearest(p, rect, pos);
        let mut lines = vec![value_text(x, &plot.axis.unit)];
        for (t, trace) in self.panes[p].traces.iter().enumerate() {
            let run = match nearest {
                Some((nt, r)) if nt == t => r,
                _ => self.shown_runs.iter().position(|&s| s).unwrap_or(0),
            };
            let values: Vec<String> = self
                .curves(trace.signal)
                .iter()
                .filter_map(|c| reading(&plot.runs[run], c, x))
                .collect();
            if values.is_empty() {
                continue;
            }
            let label = &plot.runs[run].label;
            let run_text = if plot.runs.len() > 1 {
                format!(" ({label})")
            } else {
                String::new()
            };
            lines.push(format!(
                "{}{run_text}: {}",
                self.label(&plot.signals[trace.signal].name),
                values.join(", ")
            ));
        }
        response.clone().on_hover_ui_at_pointer(|ui| {
            for line in &lines {
                ui.monospace(line);
            }
        });
    }
}

/// What a curve reads at `x`, in words: its value, or where a live run's points were
/// merged, the lowest and highest it had around there.
fn reading(run: &Run, curve: &Curve, x: f64) -> Option<String> {
    let lines = run.lines(curve.column, x, x);
    let (table, column) = lines.table();
    let value = table.value_entering(column, x)?;
    Some(match table.merged_range(column, x) {
        Some([min, max]) if min < max => format!(
            "{} to {} (old points merged)",
            value_text(min, &curve.unit),
            value_text(max, &curve.unit)
        ),
        _ => value_text(value, &curve.unit),
    })
}

/// The parts of a plot the drawing needs that are cheap to copy.
struct Header {
    axis: super::load::SignalInfo,
    runs: usize,
}

impl Plot {
    fn clone_header(&self) -> Header {
        Header {
            axis: self.axis.clone(),
            runs: self.runs.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::waves::load::{Run, SignalInfo};

    /// A plot of `y = 2·t` volts and `i = t` amps from 0 to 1 ms (11 points).
    fn ramp() -> Waves {
        let x: Vec<f64> = (0..=10).map(|i| i as f64 * 1e-4).collect();
        let v = x.iter().map(|t| 2.0 * t).collect();
        let i = x.clone();
        Waves {
            source: "ramp".into(),
            path: None,
            plots: vec![Plot {
                name: "Transient Analysis".into(),
                kind: PlotKind::Transient,
                axis: SignalInfo {
                    name: "time".into(),
                    unit: "s".into(),
                },
                log_axis: false,
                signals: vec![
                    SignalInfo {
                        name: "V(a)".into(),
                        unit: "V".into(),
                    },
                    SignalInfo {
                        name: "I(R1)".into(),
                        unit: "A".into(),
                    },
                    SignalInfo {
                        name: "x".into(),
                        unit: String::new(),
                    },
                ],
                runs: vec![Run::new(
                    String::new(),
                    Table::new(x.clone(), vec![v, i, x]).unwrap(),
                )],
                problem: None,
            }],
        }
    }

    #[test]
    fn cursors_read_the_line_and_its_differences() {
        let mut v = Viewer::new(ramp());
        v.add("v(a)").unwrap();
        assert!(v.set_cursor(0, 0.25e-3));
        assert!(v.set_cursor(1, 0.75e-3));
        assert_eq!(
            v.readout(),
            [
                "Cursor 1: V(a) at 250 µs = 500 µV",
                "Cursor 2: V(a) at 750 µs = 1.5 mV",
                "Δx = 500 µs   1/Δx = 2 kHz   Δy = 1 mV   Δy/Δx = 2 V/s",
            ]
        );
        // Outside the line: held at its end.
        v.set_cursor(1, 5.0);
        assert_eq!(v.cursor_x(1), Some(1e-3));
    }

    /// The table of the one signal of a live run.
    fn only(v: &Viewer) -> &Table {
        let [table] = v.plot().runs[0].tables() else {
            panic!("one signal");
        };
        table
    }

    fn recording(points: &Dataset) -> Tape {
        simf_core::Recording::from_dataset(points).unwrap().into()
    }

    /// The same points of a sawtooth from 0 to 1 V, which has no two alike in a row.
    fn saw(from: usize, to: usize) -> Dataset {
        let mut points = square(from, to);
        points.signals[0].values = (from..to).map(|k| (k % 40) as f64 / 39.0).collect();
        points
    }

    /// Points `from..to` of a square wave of 1 V, 40 points a period of 40 µs, high for
    /// the first half: point `k` at `k` µs.
    fn square(from: usize, to: usize) -> Dataset {
        use simf_core::{AnalysisKind, Signal, SignalKind};
        let mut time = Signal::new("time", SignalKind::Time);
        time.values = (from..to).map(|k| k as f64 * 1e-6).collect();
        let mut v = Signal::new("V(a)", SignalKind::Voltage);
        v.values = (from..to)
            .map(|k| f64::from(u8::from(k % 40 < 20)))
            .collect();
        Dataset {
            analysis: AnalysisKind::Transient,
            axis: Some(time),
            signals: vec![v],
            events: Vec::new(),
        }
    }

    /// What the viewer draws in a window.
    fn drawn(v: &mut Viewer) -> Vec<Shape> {
        fn add(shape: Shape, to: &mut Vec<Shape>) {
            match shape {
                Shape::Vec(shapes) => shapes.into_iter().for_each(|s| add(s, to)),
                shape => to.push(shape),
            }
        }
        let ctx = egui::Context::default();
        let mut shapes = Vec::new();
        // (The first frame only finds out how large things are.)
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 500.0))),
                ..egui::RawInput::default()
            };
            shapes.clear();
            let mut output = ctx.run_ui(input, |ui| v.show(ui));
            output.textures_delta.clear();
            (output.shapes.into_iter()).for_each(|s| add(s.shape, &mut shapes));
        }
        shapes
    }

    /// Two traces of a live run, whose points are at other times, both with too many to draw
    /// one by one: each is drawn from its own.
    #[test]
    fn traces_with_points_of_their_own_are_each_drawn_from_theirs() {
        let mut points = saw(0, 80_000);
        let mut square = square(0, 80_000).signals.remove(0);
        square.name = "V(b)".into();
        points.signals.insert(0, square);
        let mut v = Viewer::new(Waves::live(&points, "x"));
        v.add("V(b)").unwrap();
        v.add("V(a)").unwrap();
        let lengths: Vec<usize> = (v.plot().runs[0].tables().iter().map(Table::len)).collect();
        assert!(lengths[0] < 10_000 && lengths[1] == 80_000, "{lengths:?}");
        let shapes = drawn(&mut v);
        let mut meshes = shapes.iter().filter_map(|s| match s {
            Shape::Mesh(mesh) => Some(mesh),
            _ => None,
        });
        let mesh = meshes.next().expect("bands");
        let rect = v.plot_rect(0).unwrap();
        let place = |volts: f64| {
            rect.bottom() - v.y_scale(0, 0).unwrap().fraction(volts) as f32 * rect.height()
        };
        // A column is two periods or more wide: each band goes from 0 to 1 V, a trace's
        // line width more.
        let bands: Vec<&[egui::epaint::Vertex]> = mesh.vertices.chunks(4).collect();
        let columns = rect.width().ceil() as usize;
        assert_eq!(bands.len(), 2 * columns);
        for band in bands {
            let y = band.iter().map(|v| v.pos.y);
            let (top, bottom) = (y.clone().fold(f32::MAX, f32::min), y.fold(0.0, f32::max));
            assert!((top - (place(1.0) - 1.0)).abs() < 0.6, "{top}");
            assert!((bottom - (place(0.0) + 1.0)).abs() < 0.6, "{bottom}");
        }
    }

    #[test]
    fn a_level_stretch_of_a_live_run_gets_no_dots() {
        // Drawn: a mark at each point of the sawtooth, and none on the square wave.
        for (points, dots) in [(square(0, 41), 0), (saw(0, 41), 41)] {
            let mut v = Viewer::new(Waves::live(&points, "x"));
            v.add("V(a)").unwrap();
            assert!(v.plot().runs[0].is_live());
            let shapes = drawn(&mut v);
            let circles = shapes.iter().filter(|s| matches!(s, Shape::Circle(_)));
            assert_eq!(circles.count(), dots);
        }
    }

    #[test]
    fn a_wave_being_looked_at_keeps_its_shape_as_the_run_goes_on() {
        let mut v = Viewer::new(Waves::live(&square(0, 1), "x"));
        v.set_budget(2048);
        v.add("V(a)").unwrap();
        v.push(&square(1, 1000)).unwrap();
        // Three periods, stopped there; then the run goes on for 5000 periods.
        v.set_x(410e-6, 530e-6);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 100.0));
        let drawn = |v: &Viewer| {
            let axis = Scale::linear(0.0, 1.0);
            v.polyline(rect, &axis, only(v), 0)
        };
        let before = drawn(&v);
        assert!(!v.dense(only(&v), 400));
        for k in (1000..200_000).step_by(500) {
            v.push(&square(k, k + 500)).unwrap();
            assert!(only(&v).len() <= 2048);
        }
        assert_eq!(drawn(&v), before);
        assert!(!v.dense(only(&v), 400));
        assert!(v.set_cursor(0, 425e-6));
        assert_eq!(v.readout(), ["Cursor 1: V(a) at 425 µs = 0 V"]);

        // Elsewhere the blocks were merged: drawn by columns as the band from 0 to
        // 1 V, not as lines that were never there, and read as such.
        v.set_x(1410e-6, 1530e-6);
        let table = only(&v);
        assert!(v.dense(table, 400));
        let edges = table.edges(&v.column_edges(400));
        let bands = v.bands(rect, &Scale::linear(0.0, 1.0), table, 0, &edges);
        assert_eq!(bands.len(), 400);
        assert!(
            bands
                .iter()
                .all(|&[_, top, bottom]| (top, bottom) == (0.0, 100.0))
        );
        assert!(v.set_cursor(0, 1425e-6));
        assert!(v.set_cursor(1, 1430e-6));
        assert_eq!(
            v.readout(),
            [
                "Cursor 1: V(a) at 1.425 ms = 0 V to 1 V (old points merged)",
                "Cursor 2: V(a) at 1.43 ms = 0 V to 1 V (old points merged)",
                "Δx = 5 µs   1/Δx = 200 kHz",
            ]
        );
    }

    /// `signals` sawtooth waves, signal `s` between 0 and `s + 1`.
    fn saws(from: usize, to: usize, signals: usize) -> Dataset {
        use simf_core::{Signal, SignalKind};
        let mut points = saw(from, to);
        let one = points.signals.remove(0);
        points.signals = (0..signals)
            .map(|s| {
                let mut signal = Signal::new(format!("V({s})"), SignalKind::Voltage);
                signal.values = one.values.iter().map(|v| v * (s + 1) as f64).collect();
                signal
            })
            .collect();
        points
    }

    #[test]
    fn a_large_table_is_thinned_while_the_window_goes_on_drawing_it() {
        const SIGNALS: usize = 99;
        const BUDGET: usize = 8192;
        let mut v = Viewer::new(Waves::live(&saws(0, 1, SIGNALS), "x"));
        v.set_budget(BUDGET);
        v.add("V(98)").unwrap();
        v.follow(100e-6);
        let run = |v: &Viewer| v.plot().runs[0].clone();
        v.feed([recording(&saws(1, BUDGET, SIGNALS))]).unwrap();
        assert!(run(&v).tables().iter().all(|t| t.len() == BUDGET));
        assert!(!v.feed.is_busy());
        // One point too many: it is there at once, and nothing has been thinned yet.
        v.feed([recording(&saws(BUDGET, BUDGET + 1, SIGNALS))])
            .unwrap();
        assert!(v.feed.is_busy(), "thinned by the thread that draws");
        let before = run(&v);
        assert!(before.tables().iter().all(|t| t.len() == BUDGET + 1));
        assert_eq!(v.x_scale().hi, BUDGET as f64 * 1e-6);
        // More points come: sooner or later all of them are there, in order, and the table
        // is within its budget.
        let mut last = BUDGET + 1;
        for _ in 0..30 {
            v.feed([recording(&saws(last, last + 700, SIGNALS))])
                .unwrap();
            last += 700;
        }
        v.settle().unwrap();
        assert!(!v.feed.is_busy());
        assert_eq!(v.x_scale().hi, (last - 1) as f64 * 1e-6);
        let after = run(&v);
        assert_eq!(after.tables().len(), SIGNALS);
        let expected: Vec<f64> = (last - 100..last).map(|k| k as f64 * 1e-6).collect();
        for (s, table) in after.tables().iter().enumerate() {
            assert!(table.len() <= BUDGET, "{}", table.len());
            assert!(table.x().is_sorted());
            // What is shown is whole: the newest 100 points, and each signal's own values.
            let lines = after.lines(s, expected[0], expected[99]);
            let (near, column) = lines.table();
            assert_eq!(&near.x()[near.len() - 100..], expected);
            let newest = &near.y(column)[near.len() - 100..];
            assert_eq!(newest, &saws(last - 100, last, SIGNALS).signals[s].values);
            let e = table.extremes(0, 0.0, 1.0).unwrap();
            assert_eq!((e.min, e.max), (0.0, (s + 1) as f64));
        }
        // A copy taken before is as it was.
        assert!(before.tables().iter().all(|t| t.len() == BUDGET + 1));
        // Refused points are told of, also after a thinning.
        v.feed([recording(&saws(last, last + 2 * BUDGET, SIGNALS))])
            .unwrap();
        let refused = v
            .feed([recording(&saws(0, 1, SIGNALS))])
            .and_then(|()| v.settle());
        assert!(refused.unwrap_err().contains("go back"));
    }

    #[test]
    fn a_wave_turned_to_during_a_thinning_keeps_its_shape() {
        const BUDGET: usize = 2048;
        let mut v = Viewer::new(Waves::live(&saw(0, 1), "x"));
        v.set_budget(BUDGET);
        v.add("V(a)").unwrap();
        v.feed([recording(&saw(1, BUDGET))]).unwrap();
        // Looking at the newest points when a thinning begins, and at three old periods
        // while it goes on.
        v.set_x(1900e-6, 2047e-6);
        // (The other points wait.)
        let waiting =
            [(1, 40), (40, 90), (90, 101)].map(|(a, b)| recording(&saw(BUDGET + a, BUDGET + b)));
        v.feed(
            [recording(&saw(BUDGET, BUDGET + 1))]
                .into_iter()
                .chain(waiting),
        )
        .unwrap();
        assert!(v.is_busy());
        v.set_x(410e-6, 530e-6);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 100.0));
        let drawn = |v: &Viewer| {
            let axis = Scale::linear(0.0, 1.0);
            v.polyline(rect, &axis, only(v), 0)
        };
        let before = drawn(&v);
        v.settle().unwrap();
        assert_eq!(drawn(&v), before);
        let newest: Vec<f64> = (BUDGET..BUDGET + 101).map(|k| k as f64 * 1e-6).collect();
        assert!(only(&v).x().ends_with(&newest));
        // Each batch is thinned while the next comes: the view stays, and no point is lost.
        for k in (BUDGET + 101..60_000).step_by(500) {
            v.feed([recording(&saw(k, k + 500))]).unwrap();
            if k % 3 == 0 {
                v.settle().unwrap();
            }
        }
        v.settle().unwrap();
        assert_eq!(drawn(&v), before);
        assert!(!v.dense(only(&v), 400));
        let table = only(&v);
        assert!(table.len() <= BUDGET && table.x().is_sorted());
        let (_, end) = table.x_range().unwrap();
        let lines = v.plot().runs[0].lines(0, end - 299e-6, end);
        let near = lines.table().0;
        let last = near.x()[near.len() - 300..].to_vec();
        assert!(last.windows(2).all(|w| (w[1] - w[0] - 1e-6).abs() < 1e-12));
        // After the run its memory goes, once.
        assert!(v.feed.keeps_memory());
        v.wind_down().unwrap();
        assert!(!v.feed.keeps_memory());
    }

    /// Fast and slow signals fill the run: the fast ones must shrink to a third at once. The
    /// thinning ends, and the old stretch on the screen keeps every point.
    #[test]
    fn an_old_stretch_looked_at_is_spared_when_a_signal_must_lose_many_points() {
        let points = |from: usize, to: usize| {
            let mut points = noises(from, to, 20);
            for (s, signal) in points.signals.iter_mut().enumerate().skip(3) {
                // Every 7th point only.
                let held = |k: usize| ((k / 7 * (s + 7)) as f64 * 1.7).sin();
                signal.values = (from..to).map(held).collect();
            }
            points
        };
        for (lo, hi) in [(600, 700), (3000, 3100), (6000, 6100), (9000, 9100)] {
            let mut v = Viewer::new(Waves::live(&points(0, 1), "x"));
            let limits = super::super::load::Limits {
                tapes: 0,
                all: 60_000,
                each: 1 << 20,
            };
            v.waves.plots[0].runs[0].set_limits(limits);
            v.feed([recording(&points(1, 10_000))]).unwrap();
            v.set_x(lo as f64 * 1e-6, hi as f64 * 1e-6);
            let start = std::time::Instant::now();
            let mut last = 10_000;
            while last < 13_000 || v.is_busy() {
                assert!(start.elapsed().as_secs() < 20, "never ends, at {lo}");
                if last < 13_000 {
                    v.feed([recording(&points(last, last + 100))]).unwrap();
                    last += 100;
                }
                v.catch_up().unwrap();
                std::thread::yield_now();
            }
            let run = &v.plot().runs[0];
            assert!(run.tables().iter().map(Table::len).sum::<usize>() <= 60_000);
            let table = &run.tables()[0];
            assert!(table.has_merged(0.0, 1.0), "the noise was merged");
            let shown = table.indices(lo as f64 * 1e-6, hi as f64 * 1e-6);
            assert!(shown.len() >= 100, "{} at {lo}", shown.len());
            assert_eq!(table.x().last(), Some(&(12_999.0 * 1e-6)));
        }
    }

    /// A budget of a few blocks can leave no room for the stretch looked at: its points go too,
    /// and the thinning ends all the same.
    #[test]
    fn a_stretch_that_cannot_be_spared_does_not_keep_the_thinning_going() {
        for lo in (0..2_000).step_by(37) {
            let mut v = Viewer::new(Waves::live(&noises(0, 1, 2), "x"));
            let limits = super::super::load::Limits {
                tapes: 0,
                all: 1 << 20,
                each: 64,
            };
            v.waves.plots[0].runs[0].set_limits(limits);
            v.set_x(lo as f64 * 1e-6, (lo + 11) as f64 * 1e-6);
            v.feed([recording(&noises(1, 2_100, 2))]).unwrap();
            let start = std::time::Instant::now();
            while v.is_busy() {
                assert!(start.elapsed().as_secs() < 10, "never ends, at {lo}");
                v.catch_up().unwrap();
                std::thread::yield_now();
            }
        }
    }

    /// `signals` signals of noise, of which no point can be left out.
    fn noises(from: usize, to: usize, signals: usize) -> Dataset {
        let mut points = saws(from, to, signals);
        for (s, signal) in points.signals.iter_mut().enumerate() {
            let noise = |k: usize| ((k * (s + 7)) as f64 * 1.7).sin();
            signal.values = (from..to).map(noise).collect();
        }
        points
    }

    #[test]
    fn a_viewer_with_too_many_points_waiting_says_so() {
        let mut v = Viewer::new(Waves::live(&saws(0, 1, 2), "x"));
        assert!(!v.is_full());
        let points = crate::waves::load::LIVE_POINTS / 2 / 3;
        let signals = v.plot().signals.clone();
        v.feed.push(recording(&saws(1, points / 2, 2)), &signals);
        assert!(!v.is_full());
        v.feed
            .push(recording(&saws(points / 2, points + 2, 2)), &signals);
        assert!(v.is_full());
        v.settle().unwrap();
        assert!(!v.is_full());
        // All of them are in the tables, within their budget.
        for table in v.plot().runs[0].tables() {
            assert!(table.len() <= crate::waves::LIVE_BUDGET);
            assert_eq!(table.x().last(), Some(&((points + 1) as f64 * 1e-6)));
        }
    }

    #[test]
    fn the_low_part_of_a_square_wave_is_drawn_flat() {
        // 5 V, then 0 V but for rounding that changes sign at every point.
        let mut waves = ramp();
        let run = &mut waves.plots[0].runs[0];
        let x: Vec<f64> = (0..100).map(f64::from).collect();
        let y: Vec<f64> = (0..100)
            .map(|k| match k {
                0..50 => 5.0,
                k if k % 2 == 0 => 7e-15,
                _ => -7e-15,
            })
            .collect();
        *run = Run::new(
            String::new(),
            Table::new(x, vec![y.clone(), y.clone(), y]).unwrap(),
        );
        let mut v = Viewer::new(waves);
        v.add("V(a)").unwrap();
        v.set_x(60.0, 90.0);
        v.autoscale_y();
        let y = v.y_scales(0)[0];
        assert!(y.lo < -0.2 && y.hi > 0.2, "{y:?}");
    }

    #[test]
    fn units_choose_the_axes_and_a_third_goes_elsewhere() {
        let mut v = Viewer::new(ramp());
        assert_eq!(v.add("V(a)").unwrap(), 0);
        assert_eq!(v.add("I(R1)").unwrap(), 0);
        assert_eq!(v.pane_units(0), ["V", "A"]);
        // A third unit (none): a new pane.
        assert_eq!(v.add("x").unwrap(), 1);
        assert_eq!(v.pane_count(), 2);
        assert!(v.message().unwrap().contains("two units"));
        assert!(v.add("nope").is_err());
        // Removing the current trace drops its axis.
        v.remove_trace(0, 1);
        assert_eq!(v.pane_units(0), ["V"]);
    }

    #[test]
    fn colours_stay_with_their_trace() {
        let mut v = Viewer::new(ramp());
        v.add("V(a)").unwrap();
        v.add("I(R1)").unwrap();
        v.remove_trace(0, 0);
        // I(R1) keeps slot 1; the next trace takes the free slot 0.
        assert_eq!(v.panes[0].traces[0].slot, 1);
        v.add("V(a)").unwrap();
        assert_eq!(v.panes[0].traces[1].slot, 0);
    }

    #[test]
    fn a_full_pane_sends_the_next_trace_to_a_new_one() {
        let mut waves = ramp();
        let plot = &mut waves.plots[0];
        let x = plot.runs[0].table_of(0).0.x().to_vec();
        plot.signals = (0..9)
            .map(|k| SignalInfo {
                name: format!("V(n{k})"),
                unit: "V".into(),
            })
            .collect();
        plot.runs[0] = Run::new(String::new(), Table::new(x.clone(), vec![x; 9]).unwrap());
        let mut v = Viewer::new(waves);
        for k in 0..8 {
            assert_eq!(v.add(&format!("V(n{k})")).unwrap(), 0);
        }
        assert_eq!(v.add("V(n8)").unwrap(), 1);
        assert_eq!(v.trace_names(0).len(), MAX_TRACES);
    }

    #[test]
    fn fit_zoom_and_back() {
        let mut v = Viewer::new(ramp());
        v.add("V(a)").unwrap();
        let full = v.x_scale();
        assert_eq!((full.lo, full.hi), (0.0, 1e-3));
        // y fitted with a 5 % margin: 0 to 2 mV.
        let y = v.y_scales(0)[0];
        assert!(
            (y.lo + 1e-4).abs() < 1e-15 && (y.hi - 2.1e-3).abs() < 1e-15,
            "{y:?}"
        );
        v.set_x(2e-4, 4e-4);
        assert_eq!((v.x_scale().lo, v.x_scale().hi), (2e-4, 4e-4));
        v.back();
        assert_eq!(v.x_scale(), full);
        v.set_x(2e-4, 4e-4);
        v.fit();
        assert_eq!(v.x_scale(), full);
    }

    #[test]
    fn decimated_columns_cover_each_columns_extremes() {
        let x: Vec<f64> = (0..100_000).map(|i| i as f64).collect();
        let y: Vec<f64> = (0..100_000)
            .map(|i| if i == 50_123 { 9.0 } else { 0.0 })
            .collect();
        let table = Table::new(x, vec![y]).unwrap();
        let mut v = Viewer::new(ramp());
        v.x = Scale::linear(0.0, 99_999.0);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let axis = Scale::linear(0.0, 10.0);
        assert!(v.dense(&table, 100));
        let edges = table.edges(&v.column_edges(100));
        let bands = v.bands(rect, &axis, &table, 0, &edges);
        // A band per column, and the one-point spike reaches 90 % of the height, in
        // its own column only (and the next, which the line leaves from it).
        assert_eq!(bands.len(), 100);
        let tall: Vec<usize> = (0..100).filter(|&c| bands[c][1] < 99.0).collect();
        assert_eq!(tall, [50]);
        assert!((bands[50][1] - 10.0).abs() < 1e-3, "{:?}", bands[50]);
        assert_eq!(bands[50][2], 100.0);
        assert!((bands[50][0] - 50.5).abs() < 1e-4);
        // A drop across two columns: each band holds the line at its edges, so the
        // two join (5 V to 2.5 V at the edge, then 2.5 V to 0 V).
        let x: Vec<f64> = (0..1000).map(f64::from).collect();
        let step: Vec<f64> = (0..1000).map(|i| if i < 500 { 5.0 } else { 0.0 }).collect();
        let jump = Table::new(x, vec![step]).unwrap();
        v.x = Scale::linear(0.0, 999.0);
        let edges = jump.edges(&v.column_edges(100));
        let bands = v.bands(rect, &axis, &jump, 0, &edges);
        let c = bands.iter().position(|b| b[2] - b[1] > 10.0).unwrap();
        assert_eq!((bands[c][1], bands[c][2]), (50.0, 75.0));
        assert_eq!((bands[c + 1][1], bands[c + 1][2]), (75.0, 100.0));
        // A rise the same way: 0 V to 2.5 V, then 2.5 V to 5 V.
        let rise: Vec<f64> = (0..1000).map(|i| if i < 500 { 0.0 } else { 5.0 }).collect();
        let x: Vec<f64> = (0..1000).map(f64::from).collect();
        let up = Table::new(x, vec![rise]).unwrap();
        let bands = v.bands(rect, &axis, &up, 0, &edges);
        let c = bands.iter().position(|b| b[2] - b[1] > 10.0).unwrap();
        assert_eq!((bands[c][1], bands[c][2]), (75.0, 100.0));
        assert_eq!((bands[c + 1][1], bands[c + 1][2]), (50.0, 75.0));
        // A jump at a column's edge (two points at x = 500, the edge of columns 49 and
        // 50), up and down: neighbouring bands always meet, so the line has no gap.
        let x: Vec<f64> = (0..=500).chain(500..1000).map(f64::from).collect();
        v.x = Scale::linear(0.0, 1000.0);
        let edges_at_500 = |t: &Table| t.edges(&v.column_edges(100));
        for (a, b) in [(0.0, 5.0), (5.0, 0.0)] {
            let y: Vec<f64> = (0..x.len()).map(|i| if i <= 500 { a } else { b }).collect();
            let jump = Table::new(x.clone(), vec![y]).unwrap();
            let bands = v.bands(rect, &axis, &jump, 0, &edges_at_500(&jump));
            for w in bands.windows(2) {
                let ([_, top0, bottom0], [_, top1, bottom1]) = (w[0], w[1]);
                assert!(top1 <= bottom0 && top0 <= bottom1, "{a}->{b}: {w:?}");
            }
        }
        // Zoomed in: the points themselves, one more on each side.
        v.x = Scale::linear(100.0, 150.0);
        assert!(!v.dense(&table, 100));
        let lines = v.polyline(rect, &axis, &table, 0);
        assert_eq!(lines[0].len(), 53);
    }

    #[test]
    fn minus_infinity_breaks_the_line() {
        let table = Table::new(
            vec![0.0, 1.0, 2.0, 3.0],
            vec![vec![1.0, f64::NEG_INFINITY, 1.0, 2.0]],
        )
        .unwrap();
        let mut v = Viewer::new(ramp());
        v.x = Scale::linear(0.0, 3.0);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let lines = v.polyline(rect, &Scale::linear(0.0, 3.0), &table, 0);
        assert_eq!(lines.iter().map(Vec::len).collect::<Vec<_>>(), [2]);
    }

    /// The y (in screen points) where `line` crosses screen x `sx`.
    fn y_at(line: &[Pos2], sx: f32) -> f32 {
        let k = line
            .windows(2)
            .position(|w| w[0].x <= sx && sx <= w[1].x)
            .unwrap();
        let (a, b) = (line[k], line[k + 1]);
        a.y + (b.y - a.y) * (sx - a.x) / (b.x - a.x)
    }

    #[test]
    fn far_points_are_drawn_at_their_true_height() {
        // Two points 1 ms apart, a view 10 µs wide: the line is cut where it leaves
        // the view (in f64), never squeezed, so it crosses the edges at the true values.
        let table = Table::new(vec![0.0, 1e-3], vec![vec![0.0, 1.0], vec![0.0, 10.0]]).unwrap();
        let mut v = Viewer::new(ramp());
        v.x = Scale::linear(0.10e-3, 0.11e-3);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let axis = Scale::linear(0.05, 1.15);
        let to_y = |value: f64| 100.0 - ((value - 0.05) / 1.1 * 100.0) as f32;
        for (column, gain) in [(0, 1.0), (1, 10.0)] {
            let lines = v.polyline(rect, &axis, &table, column);
            assert_eq!(lines.len(), 1, "{lines:?}");
            assert!(
                (y_at(&lines[0], 0.0) - to_y(0.10 * gain)).abs() < 1e-3,
                "{lines:?}"
            );
            assert!(
                (y_at(&lines[0], 100.0) - to_y(0.11 * gain)).abs() < 1e-3,
                "{lines:?}"
            );
            // Cut to one pane beyond each side: no enormous numbers for the tessellator.
            let inside = |v: f32| (-100.01..=200.01).contains(&v);
            assert!(
                lines[0].iter().all(|p| inside(p.x) && inside(p.y)),
                "{lines:?}"
            );
        }
        // A point far beyond, and a point far below: the visible part keeps its slope.
        let steep = Table::new(vec![0.0, 1.0], vec![vec![-1e6, 1e6]]).unwrap();
        v.x = Scale::linear(0.5 - 1e-6, 0.5 + 1e-6);
        let axis = Scale::linear(-2.0, 2.0);
        let lines = v.polyline(rect, &axis, &steep, 0);
        assert_eq!(lines.len(), 1);
        assert!((y_at(&lines[0], 0.0) - 100.0).abs() < 1e-2, "{lines:?}");
        assert!(y_at(&lines[0], 100.0).abs() < 1e-2, "{lines:?}");
    }

    /// The ramp with a second run, ten times larger.
    fn stepped() -> Waves {
        let mut w = ramp();
        let x: Vec<f64> = (0..=10).map(|i| i as f64 * 1e-4).collect();
        let v = x.iter().map(|t| 20.0 * t).collect();
        let i = x.iter().map(|t| 10.0 * t).collect();
        let plot = &mut w.plots[0];
        plot.runs[0].label = "run 1".into();
        plot.runs.push(Run::new(
            "run 2".into(),
            Table::new(x.clone(), vec![v, i, x]).unwrap(),
        ));
        w
    }

    #[test]
    fn removing_a_pane_keeps_cursors_and_the_active_pane_on_their_panes() {
        let mut v = Viewer::new(ramp());
        v.add("V(a)").unwrap();
        v.add_pane();
        v.add("I(R1)").unwrap();
        v.add_pane();
        v.add("x").unwrap();
        v.select_trace(2, 0);
        assert!(v.set_cursor(0, 0.5e-3));
        v.select_trace(1, 0);
        v.remove_pane(0);
        assert_eq!(v.pane_count(), 2);
        assert_eq!(v.active_pane(), 0, "the I(R1) pane is still the active one");
        assert_eq!(v.trace_names(0), ["I(R1)"]);
        assert_eq!(v.cursors[0].map(|c| c.pane), Some(1));
        assert_eq!(v.readout()[0], "Cursor 1: x at 500 µs = 500 µ");
    }

    #[test]
    fn hidden_runs_leave_the_y_fit() {
        let mut v = Viewer::new(stepped());
        v.add("V(a)").unwrap();
        assert!(v.y_scales(0)[0].hi > 0.02);
        v.show_run(1, false);
        v.autoscale_y();
        let s = v.y_scales(0)[0];
        assert!(s.hi > 0.002 && s.hi < 0.0025, "{s:?}");
    }

    #[test]
    fn log_x_switches_on_and_off() {
        let mut w = ramp();
        let x: Vec<f64> = (0..=30).map(|i| 10f64.powf(f64::from(i) / 10.0)).collect();
        let y = vec![1.0; x.len()];
        w.plots[0].runs[0] = Run::new(
            String::new(),
            Table::new(x, vec![y.clone(), y.clone(), y]).unwrap(),
        );
        let mut v = Viewer::new(w);
        v.fit();
        assert!(!v.x_scale().log);
        v.set_log_x(true);
        assert!(v.x_scale().log);
        v.set_log_x(false);
        assert!(!v.x_scale().log);
    }

    #[test]
    fn a_plot_without_runs_takes_no_traces() {
        let mut w = ramp();
        w.plots[0].runs.clear();
        w.plots[0].problem = Some("the x axis goes back".into());
        let mut v = Viewer::new(w);
        assert!(v.add("V(a)").is_err() || v.trace_names(0).is_empty());
        assert!(v.trace_names(0).is_empty());
        assert!(
            v.message().is_some_and(|m| m.contains("goes back")),
            "{:?}",
            v.message()
        );
    }

    #[test]
    fn log_y_with_nothing_in_view_keeps_its_scale() {
        let mut v = Viewer::new(ramp());
        v.add("V(a)").unwrap();
        v.set_x(5.0, 6.0);
        v.set_log_y(0, 0, true);
        v.autoscale_y();
        let s = v.y_scales(0)[0];
        assert!(s.lo.is_finite() && s.hi.is_finite() && s.lo < s.hi, "{s:?}");
        assert!(s.fraction(1e-3).is_finite(), "{s:?}");
    }

    #[test]
    fn back_restores_each_axis_by_its_unit() {
        let mut v = Viewer::new(ramp());
        v.add("V(a)").unwrap();
        v.add("I(R1)").unwrap();
        assert_eq!(v.pane_units(0), ["V", "A"]);
        let before = v.y_scales(0);
        v.set_x(0.0, 0.5e-3);
        v.remove_trace(0, 0);
        v.add("V(a)").unwrap();
        assert_eq!(v.pane_units(0), ["A", "V"]);
        v.back();
        assert_eq!(v.y_scales(0), [before[1], before[0]]);
        // A pane added meanwhile keeps the older views.
        v.set_x(0.0, 0.5e-3);
        v.set_x(0.0, 0.25e-3);
        v.add_pane();
        v.back();
        assert_eq!(v.x_scale().hi, 0.5e-3);
        v.back();
        assert_eq!(v.x_scale().hi, 1e-3);
    }

    #[test]
    fn a_fit_that_changes_nothing_is_not_remembered() {
        let mut v = Viewer::new(ramp());
        v.add("V(a)").unwrap();
        v.set_x(0.0, 0.5e-3);
        v.fit();
        let n = v.history.len();
        v.fit();
        v.autoscale_y();
        v.set_x(v.x.lo, v.x.hi);
        assert_eq!(v.history.len(), n);
    }

    #[test]
    fn a_cursor_key_over_an_empty_pane_places_nothing() {
        let mut v = Viewer::new(ramp());
        v.add("V(a)").unwrap();
        v.select_trace(0, 0);
        v.add_pane();
        assert!(!v.cursor_at_pane(0, 1, 0.5e-3));
        assert_eq!(v.cursor_x(0), None);
        assert!(v.cursor_at_pane(0, 0, 0.5e-3));
        assert_eq!(v.cursors[0].map(|c| c.pane), Some(0));
    }

    #[test]
    fn far_apart_points_get_dots() {
        let table = Table::new(
            (0..5).map(f64::from).collect(),
            vec![vec![0.0, 1.0, 0.0, 1.0, 0.0]],
        )
        .unwrap();
        let mut v = Viewer::new(ramp());
        v.x = Scale::linear(0.0, 4.0);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 100.0));
        let lines = v.polyline(rect, &Scale::linear(0.0, 1.0), &table, 0);
        assert_eq!(dots(&lines, 100.0).len(), 5);
        // 9 points across 100: about 11 apart, too close.
        let close = Table::new((0..9).map(f64::from).collect(), vec![vec![0.5; 9]]).unwrap();
        v.x = Scale::linear(0.0, 8.0);
        let lines = v.polyline(rect, &Scale::linear(0.0, 1.0), &close, 0);
        assert!(dots(&lines, 100.0).is_empty());
    }

    #[test]
    fn run_colours_shade_towards_the_text() {
        let base = Color32::from_rgb(0x33, 0x8c, 0xed);
        assert_eq!(run_color(base, Color32::WHITE, 0, 1), base);
        assert_eq!(run_color(base, Color32::WHITE, 0, 5), base);
        assert_ne!(run_color(base, Color32::WHITE, 4, 5), base);
    }
}
