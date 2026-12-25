//! Probes on the sheet: placing them with the Probe tool, what each reads, and the
//! text of their tags.

use std::collections::HashMap;

use simf_schematic::{
    ItemId, Point, ProbeKind, Reading, Rotation, is_connection_point, nets_at, pin_reading,
    probe_reading,
};

use super::{PIN_PIXELS, SimfApp, operating_point, unit_of};
use crate::canvas::{ProbeTag, TagState, idle_text};
use crate::properties::ProbeView;
use crate::run::nearest;
use crate::waves::Viewer;
use crate::waves::scale::engineering;

impl SimfApp {
    /// The pin whose end is nearest `at` on the sheet, within [`PIN_PIXELS`]: its
    /// part, its index and its name. Where pins of several parts meet, the pin of the
    /// part whose middle (the mean of its pins) is nearest.
    pub(super) fn pin_near(&self, at: [f32; 2]) -> Option<(ItemId, usize, String)> {
        let tolerance = PIN_PIXELS / self.view.scale;
        let mut candidates = Vec::new();
        for part in &self.document.schematic().parts {
            let Ok(pins) = self.catalog.pins(part) else {
                continue;
            };
            let n = pins.len().max(1) as f32;
            let middle = [
                pins.iter().map(|p| p.at.x as f32).sum::<f32>() / n,
                pins.iter().map(|p| p.at.y as f32).sum::<f32>() / n,
            ];
            let side = (middle[0] - at[0]).hypot(middle[1] - at[1]);
            for (k, pin) in pins.iter().enumerate() {
                let distance = (pin.at.x as f32 - at[0]).hypot(pin.at.y as f32 - at[1]);
                if distance <= tolerance {
                    candidates.push((distance, side, (part.id, k, pin.name.clone())));
                }
            }
        }
        nearest(candidates)
    }

    /// A click of the Probe tool at `at`: on a probe, selects it; on the end of a pin,
    /// places a current probe there; on a wire (or a label, junction or ground), a
    /// voltage probe at the nearest grid point. Says in the status line what it did, or
    /// why not.
    pub fn place_probe_at(&mut self, at: [f32; 2]) {
        self.refresh_netlist();
        let tolerance = PIN_PIXELS / self.view.scale;
        let schematic = self.document.schematic();
        if let Some(id) = simf_schematic::hit_drawn(
            schematic,
            &self.catalog,
            at,
            tolerance,
            self.editor.tag_boxes(),
        )
        .filter(|&id| schematic.probe(id).is_some())
        {
            self.document.select([id]);
            return;
        }
        if let Some((part, k, pin)) = self.pin_near(at) {
            let reading = pin_reading(schematic.part(part).expect("found"), k, &pin);
            if let Reading::Nothing(why) = reading {
                self.status = Some(why);
                return;
            }
            let mut added = None;
            self.document.change("Probe", |s| {
                added = Some(s.add_current_probe(part, pin));
            });
            if let Some(id) = added {
                self.document.select([id]);
                self.status = Some(format!("Placed a current probe: {}", self.probe_says(id)));
            }
            return;
        }
        let point = Point::new(at[0].round() as i32, at[1].round() as i32);
        if !is_connection_point(schematic, &self.catalog, point) {
            self.status = Some("Nothing there: click a wire, or the end of a pin".into());
            return;
        }
        if let Some(Ok(generated)) = self.netlist.as_ref().map(|n| &n.result) {
            let nets = nets_at(schematic, &self.catalog, &generated.connectivity, point);
            if nets.len() > 1 {
                self.status = Some(format!(
                    "Nets {} cross here without a junction: click one of the wires away from the crossing",
                    nets.join(" and ")
                ));
                return;
            }
        }
        let mut added = None;
        self.document.change("Probe", |s| {
            added = Some(s.add_voltage_probe(point, Rotation::R0));
        });
        if let Some(id) = added {
            self.document.select([id]);
            self.status = Some(format!("Placed a voltage probe: {}", self.probe_says(id)));
        }
    }

    /// What the probe `id` reads now, in the schematic as it is.
    pub(super) fn probe_reads(&self, id: ItemId) -> Option<Reading> {
        let schematic = self.document.schematic();
        let probe = schematic.probe(id)?;
        let connectivity = match self.netlist.as_ref().map(|n| &n.result) {
            Some(Ok(generated)) => Some(&generated.connectivity),
            _ => None,
        };
        Some(probe_reading(schematic, &self.catalog, connectivity, probe))
    }

    /// What the probe `id` reads, in words: `V(out)`, `I(R1)`, or why it reads
    /// nothing.
    fn probe_says(&self, id: ItemId) -> String {
        match self.probe_reads(id) {
            Some(Reading::Nothing(why)) => why,
            Some(Reading::Ground) => "V(0), ground: always 0 V".into(),
            Some(reading) => reading.signal().unwrap_or_default().to_string(),
            None => String::new(),
        }
    }

    /// The value `reading` has now, or why it has none:
    ///
    /// - during a live run, the newest value the run recorded;
    /// - after a run of the circuit as it is ([`SimfApp::results_current`]): an
    ///   operating point's value; after a transient or a DC sweep shown in the viewer,
    ///   the value at cursor 1, or at the end of the (first) run without one;
    /// - ground is 0 V whenever there is a run to read.
    ///
    /// The value comes with where it was read (`now`, `at 1 ms (cursor 1)`).
    pub(super) fn probe_value(&self, reading: &Reading) -> Result<(f64, String), String> {
        let Some(signal) = reading.signal() else {
            return Err(match reading {
                Reading::Nothing(why) => why.clone(),
                _ => String::new(),
            });
        };
        // Messages name parts as the sheet does, not as the run (`I(LED1:a)`).
        let shown = crate::run::sheet::shown_name(signal, self.document.schematic());
        if self.live.is_some() {
            if *reading == Reading::Ground {
                return Ok((0.0, "now".into()));
            }
            return match self.waves.as_ref().and_then(|v| v.newest(signal)) {
                Some(value) => Ok((value, "now".into())),
                None if self.waves.is_none() => Err("The live run has no points yet".into()),
                None => Err(format!(
                    "{shown} is not recorded in this live run: it will be from the next run"
                )),
            };
        }
        let Some(results) = &self.results else {
            return Err("Press Play (F5) to see its value".into());
        };
        if !self.results_current() {
            return Err("The circuit changed since the last run: run it again".into());
        }
        if *reading == Reading::Ground {
            return Ok((0.0, String::new()));
        }
        if let Some(op) = operating_point(&results.simulation) {
            return crate::run::sheet::value(op, signal)
                .map(|v| (v, "at the operating point".to_string()))
                .ok_or_else(|| format!("{shown} is not recorded: run again to record it"));
        }
        let analysis = results
            .simulation
            .runs
            .first()
            .and_then(|r| r.datasets.first());
        if analysis.is_some_and(|d| d.analysis == simf_core::AnalysisKind::Ac) {
            return Err(format!(
                "An AC analysis gives no single value: plot {shown} to see it"
            ));
        }
        if analysis.is_some_and(|d| {
            matches!(
                d.analysis,
                simf_core::AnalysisKind::Noise | simf_core::AnalysisKind::TransferFunction
            )
        }) {
            return Err(format!(
                "A noise analysis or a .tf does not give {shown}: run a .op, .dc or .tran to see it"
            ));
        }
        if !self.waves_from_run {
            return Err("The viewer shows a waveform file: run again to see the value".into());
        }
        match self.value_at_cursor(signal) {
            Some((value, at)) => {
                let unit = self
                    .waves
                    .as_ref()
                    .map_or("", |v| v.plot().axis.unit.as_str());
                let place = engineering(at.at, unit);
                Ok((
                    value,
                    if at.cursor {
                        format!("at {place} (cursor 1)")
                    } else {
                        format!("at {place} (the end)")
                    },
                ))
            }
            None => Err(format!("{shown} is not recorded: run again to record it")),
        }
    }

    /// What each probe's tag says now.
    pub fn probe_tags(&self) -> HashMap<ItemId, ProbeTag> {
        self.document
            .schematic()
            .probes
            .iter()
            .map(|probe| {
                let idle = idle_text(&probe.kind).to_string();
                let tag = match self.probe_reads(probe.id) {
                    Some(Reading::Nothing(_)) | None => ProbeTag {
                        text: idle,
                        state: TagState::Broken,
                    },
                    Some(reading) => match self.probe_value(&reading) {
                        Ok((value, _)) => ProbeTag {
                            text: engineering(value, unit_of(reading.signal().unwrap_or("V("))),
                            state: TagState::Value,
                        },
                        Err(_) => ProbeTag {
                            text: idle,
                            state: TagState::Idle,
                        },
                    },
                };
                (probe.id, tag)
            })
            .collect()
    }

    /// The probe's value in words: `V(out) = 2.35 V (now)`, or what it reads and why
    /// it has no value.
    fn probe_value_text(&self, reading: &Reading) -> String {
        let says = match reading {
            Reading::Nothing(why) => return why.clone(),
            Reading::Ground => "V(0), ground".to_string(),
            other => other.signal().unwrap_or_default().to_string(),
        };
        match self.probe_value(reading) {
            Ok((value, place)) => {
                let unit = unit_of(reading.signal().unwrap_or("V("));
                let place = if place.is_empty() {
                    String::new()
                } else {
                    format!(" {place}")
                };
                format!("{says} = {}{place}", engineering(value, unit))
            }
            Err(why) => format!("{says}. {why}"),
        }
    }

    /// What the pointer over the probe `id` says.
    pub(super) fn probe_hover(&self, id: ItemId) -> Option<String> {
        let probe = self.document.schematic().probe(id)?;
        let what = match probe.kind {
            ProbeKind::Voltage { .. } => "Voltage probe",
            ProbeKind::Current { .. } => "Current probe",
        };
        let reading = self.probe_reads(id)?;
        Some(format!("{what}: {}", self.probe_value_text(&reading)))
    }

    /// The signals the probes read, for a run's first viewer ([`SimfApp::plot_if_empty`]):
    /// voltages first, then currents, in the sheet's order; not ground.
    pub(super) fn probe_signals(&self) -> Vec<String> {
        {
            let schematic = self.document.schematic();
            let mut voltages = Vec::new();
            let mut currents = Vec::new();
            for probe in &schematic.probes {
                let Some(reading) = self.probe_reads(probe.id) else {
                    continue;
                };
                let Some(signal) = reading.signal().filter(|_| reading != Reading::Ground) else {
                    continue;
                };
                match probe.kind {
                    ProbeKind::Voltage { .. } => voltages.push(signal.to_string()),
                    ProbeKind::Current { .. } => currents.push(signal.to_string()),
                }
            }
            voltages.into_iter().chain(currents).collect()
        }
    }

    /// Puts `signals` (the probes') in `viewer` when none of its panes holds a trace: a
    /// run's first viewer, or one emptied. A viewer with traces is left as it is;
    /// signals the run did not record are left out.
    pub(super) fn plot_if_empty(viewer: &mut Viewer, signals: &[String]) {
        if (0..viewer.pane_count()).any(|p| !viewer.trace_names(p).is_empty()) {
            return;
        }
        for signal in signals {
            if !viewer.trace_names(0).contains(signal) {
                let _ = viewer.add(signal);
            }
        }
    }

    /// Plots what the probe `id` reads in the viewer (a double click on it, or a click
    /// during a live run), or says why not.
    pub fn plot_probe(&mut self, id: ItemId) {
        self.refresh_netlist();
        match self.probe_reads(id) {
            Some(Reading::Nothing(why)) => self.status = Some(why),
            Some(Reading::Ground) => self.status = Some("That is ground: 0 V".into()),
            Some(reading) => {
                let signal = reading.signal().unwrap_or_default().to_string();
                self.plot_signal(&signal);
            }
            None => {}
        }
    }

    /// What the property pane shows for the selected probe, when one alone is
    /// selected.
    pub(super) fn probe_view(&self) -> Option<ProbeView> {
        let mut selection = self.document.selection().iter();
        let (Some(&id), None) = (selection.next(), selection.next()) else {
            return None;
        };
        let probe = self.document.schematic().probe(id)?;
        let reading = self.probe_reads(id)?;
        let value = match &reading {
            Reading::Nothing(_) => None,
            _ => Some(self.probe_value_text(&reading)),
        };
        Some(ProbeView {
            voltage: matches!(probe.kind, ProbeKind::Voltage { .. }),
            value,
            reads: match &reading {
                Reading::Nothing(why) => Err(why.clone()),
                Reading::Ground => Ok("V(0), ground: always 0 V".into()),
                other => Ok(other.signal().unwrap_or_default().to_string()),
            },
            signal: reading.signal().map(str::to_string),
        })
    }
}
