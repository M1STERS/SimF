//! A live run: an open-ended transient on its own thread, paced to real time (ahead by
//! at most one step, or [`MAX_LEAD`] after a slow stretch), which the window works while
//! it runs (a knob turned, a button pressed, text typed into a serial line, a generator retuned) and whose
//! points it takes as they come.
//!
//! The thread owns the simulator. The window sends it [`Command`]s; between the short
//! pieces it advances the run by, the thread applies them at the run's time, as
//! [`LiveParameter::set`] and [`Simulator::append_waveform`] do. A chip with a radio has
//! SimF's simulated network there too, and its page a port of this computer when the window
//! asks ([`super::gateway`]). Points and events wait
//! in a buffer the window empties each frame ([`LiveJob::take`]); the thread keeps none.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use simf_core::waveform::FunctionSettings;
use simf_core::{Event, Progress, ScreenEvent, SimError, Simulator, Tape, TransientRun};
use simf_net::{Network, Settings};
use simf_netlist::arduino::Used;
use simf_netlist::progress::{Progress as Building, Step};
use simf_netlist::{
    AnalysisCommand, ElementKind, LiveParameter, Netlist, ParseError, RunError, prepare,
};
use simf_radio::phone::{Action, Phone, View};

use super::gateway::{Gateway, Page};
use super::worker::Request;

/// The most a live run catches up after it has been behind. A program that is busy and then
/// waits, as one that writes to a display and calls `delay()`, may be slower than real time in
/// the first part and much faster in the second: over both it keeps to real time. Behind by
/// more than this, the run does not race to catch up, so over any stretch of time it runs at
/// most this much more than real time (and its last step).
pub const MAX_LEAD: f64 = 0.25;

/// The longest a piece of the run may take to compute, but for its last step: commands wait
/// about this long at most, whatever the circuit does.
const PIECE: Duration = Duration::from_millis(5);

/// The longest the thread waits for a command when it has nothing to do.
const IDLE: Duration = Duration::from_millis(10);

/// The longest piece while a chip's page is being fetched: what goes to and fro waits for the
/// end of a piece.
const PAGE_PIECE: f64 = 1e-3;

/// The values (times and signal values of the points) waiting for the window at
/// which the run waits instead of going on (a window that is not drawn, minimized,
/// takes none): 2^24. Every signal counts at every point, though a list only holds those
/// that change, as the parts on the sheet that read a signal read it at every point.
const PENDING_LIMIT: usize = 1 << 24;

/// Real time, as a run is paced by.
pub trait Clock: Send + Sync {
    /// Seconds since a fixed moment; never less than before.
    fn seconds(&self) -> f64;
}

/// The wall clock.
#[derive(Debug)]
pub struct WallClock(Instant);

impl WallClock {
    /// A clock starting now.
    pub fn new() -> Self {
        Self(Instant::now())
    }
}

impl Default for WallClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for WallClock {
    fn seconds(&self) -> f64 {
        self.0.elapsed().as_secs_f64()
    }
}

/// A clock moved by hand, for tests: the run goes only as far as it says.
#[derive(Debug, Default)]
pub struct ManualClock(AtomicU64);

impl ManualClock {
    /// A clock at 0 s.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets it to `seconds` (not less than now).
    pub fn set(&self, seconds: f64) {
        let now = self.seconds();
        self.0.store(seconds.max(now).to_bits(), Ordering::SeqCst);
    }

    /// Moves it on by `seconds`.
    pub fn advance(&self, seconds: f64) {
        self.set(self.seconds() + seconds);
    }
}

impl Clock for ManualClock {
    fn seconds(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::SeqCst))
    }
}

/// What the window asks of a live run.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Sets a live parameter (`x1.position`) at the run's time.
    Set {
        /// `instance.parameter`.
        parameter: String,
        /// Its new value.
        value: f64,
    },
    /// Types `bytes` into the `uart()` source `source`, after what it is sending.
    Type {
        /// The source's name.
        source: String,
        /// The baud to send them at; `None`: the source's own.
        baud: Option<u32>,
        /// What to send.
        bytes: Vec<u8>,
    },
    /// Sends `bytes` from the computer on the USB port of the chip `chip`.
    TypeUsb {
        /// The chip (`XU1:chip`).
        chip: String,
        /// What to send.
        bytes: Vec<u8>,
    },
    /// Sets a function generator's source to `settings` at the run's time, its phase
    /// going on ([`Simulator::retune`]).
    Retune {
        /// The source's name (`X2:out`).
        source: String,
        /// What it makes from now on.
        settings: FunctionSettings,
    },
    /// The user did something with SimF's phone.
    Phone(Action),
    /// Sets what the user set of the network of the chip `chip`.
    SetNetwork {
        /// The chip (`XU1:chip`).
        chip: String,
        /// Its settings.
        settings: Settings,
    },
    /// Opens a port of this computer for the page of the chip `chip`, or, if it is open,
    /// sends it to another port of the chip.
    OpenPage {
        /// The chip (`XU1:chip`).
        chip: String,
        /// The chip's port.
        chip_port: u16,
        /// This computer's port, if it is free.
        wanted: Option<u16>,
    },
    /// Closes that port.
    ClosePage {
        /// The chip (`XU1:chip`).
        chip: String,
    },
    /// Holds the run where it is; real time spent paused does not count.
    Pause,
    /// Goes on after a pause.
    Resume,
    /// Ends the run.
    Stop,
}

/// Why a live run ended.
#[derive(Debug)]
pub enum End {
    /// Stopped by the window.
    Stopped,
    /// The netlist could not be read.
    Parse(ParseError),
    /// The netlist is not one that runs live: why.
    Refused(String),
    /// The circuit could not be built.
    Run(RunError),
    /// The simulation failed (its points up to then were given): an analysis error of
    /// the `.tran` line.
    Failed(RunError),
    /// The thread itself failed (a bug): what it said.
    Crashed(String),
}

/// Where a live run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Reading the netlist (building firmware) and finding the operating point.
    Starting,
    /// Running.
    Running,
    /// Paused.
    Paused,
    /// Ended (see [`LiveJob::take_end`]).
    Ended,
}

/// How a live run is going.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Status {
    /// Where it is.
    pub state: State,
    /// The time of its last point, in seconds.
    pub time: f64,
    /// Simulated seconds per real second over about the last second, once known;
    /// `None` while paused, and for half a second after starting or resuming.
    pub speed: Option<f64>,
}

/// The network of a chip with a radio, now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChipNetwork {
    /// The chip (`XU1:chip`).
    pub chip: String,
    /// How it stands.
    pub network: simf_net::Status,
    /// Its page's port on this computer, if it is open.
    pub page: Option<Page>,
}

/// What a live run gave since the window last took.
#[derive(Debug, Default)]
pub struct Output {
    /// Its new points, in time order, in one or more lists (the first take has the initial
    /// point).
    pub points: Vec<Tape>,
    /// Its new events, in the order they were logged.
    pub events: Vec<Event>,
    /// What its parts' screens showed, each part's in time order.
    pub screens: Vec<ScreenEvent>,
    /// What the run said about the window's commands (a value refused, a source not
    /// found).
    pub notices: Vec<String>,
}

impl Output {
    /// The number of points the engine stopped at. (Those of the stored waveforms it played
    /// in between are not counted: they are not written out.)
    pub fn len(&self) -> usize {
        let points = |tape: &Tape| tape.solved().len() + tape.stops();
        self.points.iter().map(points).sum()
    }

    /// The number of values: each point's time and its signals' values, also those that repeat
    /// the one before and are not stored.
    pub fn values(&self) -> usize {
        let each = |tape: &Tape| tape.solved().tracks().len() + 1;
        self.len() * self.points.first().map_or(0, each)
    }

    /// Whether it has nothing at all.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
            && self.events.is_empty()
            && self.screens.is_empty()
            && self.notices.is_empty()
    }

    /// Adds points to the last list, or in a new one when that is long: joining many points
    /// to many costs more than computing them.
    fn append(&mut self, points: Tape) {
        match self.points.last_mut() {
            Some(last) if last.stored() < JOINED_UP_TO => last.join(points),
            _ => self.points.push(points),
        }
    }
}

/// The values of a list of points from which on it is not joined to: 512 KiB.
const JOINED_UP_TO: usize = 1 << 16;

/// What the thread and the window share.
#[derive(Debug)]
struct Shared {
    state: State,
    time: f64,
    speed: Option<f64>,
    pending: Output,
    end: Option<End>,
    /// The netlist's live parameters and `uart()` sources, once it is read.
    live: Vec<LiveParameter>,
    uarts: Vec<String>,
    usb_chips: Vec<String>,
    notes: Vec<String>,
    libraries: Vec<(PathBuf, Vec<Used>)>,
    /// The simulator's warnings so far, such as a start from power-on, and what the
    /// chips' networks had to say.
    warnings: Vec<String>,
    /// How many of them are the simulator's.
    from_simulator: usize,
    networks: Vec<ChipNetwork>,
    /// What SimF's phone shows, once a chip has used Bluetooth, and what its serial line said
    /// that the window has not taken.
    phone: Option<View>,
    phone_line: Vec<u8>,
    /// The `.tran` stop time, once the netlist is read.
    scale: Option<f64>,
}

/// A live run on its own thread.
#[derive(Debug)]
pub struct LiveJob {
    commands: Sender<Command>,
    shared: Arc<Mutex<Shared>>,
    handle: Option<JoinHandle<()>>,
    building: Building,
}

impl LiveJob {
    /// Starts `request` live, paced by `clock`. Its netlist must have one `.tran` and
    /// no `.step`; the transient runs open-ended, its stop time only setting the scale.
    pub fn start(request: Request, clock: Arc<dyn Clock>) -> Self {
        Self::start_with(request, clock, PENDING_LIMIT)
    }

    fn start_with(request: Request, clock: Arc<dyn Clock>, pending_limit: usize) -> Self {
        let (commands, inbox) = mpsc::channel();
        let building = request.options.firmware.progress.clone();
        let shared = Arc::new(Mutex::new(Shared {
            state: State::Starting,
            time: 0.0,
            speed: None,
            pending: Output::default(),
            end: None,
            live: Vec::new(),
            uarts: Vec::new(),
            usb_chips: Vec::new(),
            notes: Vec::new(),
            libraries: Vec::new(),
            warnings: Vec::new(),
            from_simulator: 0,
            networks: Vec::new(),
            phone: None,
            phone_line: Vec::new(),
            scale: None,
        }));
        let handle = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("simf-live".into())
                .spawn(move || {
                    let mut worker = Worker {
                        shared: &shared,
                        clock: &*clock,
                        inbox,
                        waiting: VecDeque::new(),
                        phone: Phone::new(),
                        nets: Vec::new(),
                        pending_limit,
                    };
                    let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        worker.run(request)
                    }))
                    .unwrap_or_else(|panic| End::Crashed(said(&panic)));
                    let mut shared = lock(&shared);
                    shared.state = State::Ended;
                    shared.speed = None;
                    shared.end = Some(end);
                })
                .expect("a thread can be started")
        };
        Self {
            commands,
            shared,
            handle: Some(handle),
            building,
        }
    }

    /// The program it builds now, while it starts.
    pub fn building(&self) -> Option<Step> {
        self.building.now()
    }

    fn send(&self, command: Command) -> Result<(), String> {
        self.commands
            .send(command)
            .map_err(|_| "the live run has ended".to_string())
    }

    /// Sets the live parameter `parameter` (`x1.position`) to `value` at the run's time.
    pub fn set(&self, parameter: &str, value: f64) -> Result<(), String> {
        self.send(Command::Set {
            parameter: parameter.to_string(),
            value,
        })
    }

    /// Types `bytes` into the `uart()` source `source`, at `baud` or, with `None`, at
    /// the source's own.
    pub fn type_bytes(&self, source: &str, bytes: &[u8], baud: Option<u32>) -> Result<(), String> {
        self.send(Command::Type {
            source: source.to_string(),
            baud,
            bytes: bytes.to_vec(),
        })
    }

    /// Sends `bytes` from the computer on the USB Serial/JTAG of the chip `chip`
    /// (`XU1:chip`), one of [`LiveJob::usb_chips`].
    pub fn type_usb(&self, chip: &str, bytes: &[u8]) -> Result<(), String> {
        self.send(Command::TypeUsb {
            chip: chip.to_string(),
            bytes: bytes.to_vec(),
        })
    }

    /// Sets the function generator's source `source` (`X2:out`) to `settings` at the
    /// run's time.
    pub fn retune(&self, source: &str, settings: &FunctionSettings) -> Result<(), String> {
        self.send(Command::Retune {
            source: source.to_string(),
            settings: settings.clone(),
        })
    }

    /// Sets the network of the chip `chip` (`XU1:chip`). A chip that has none takes no
    /// notice.
    pub fn set_network(&self, chip: &str, settings: Settings) -> Result<(), String> {
        self.send(Command::SetNetwork {
            chip: chip.to_string(),
            settings,
        })
    }

    /// Opens a port of this computer, `wanted` if it is free, for port `chip_port` of the
    /// chip `chip` (`XU1:chip`): [`LiveJob::networks`] tells which. Once open, it goes to
    /// `chip_port` from now on.
    pub fn open_page(&self, chip: &str, chip_port: u16, wanted: Option<u16>) -> Result<(), String> {
        self.send(Command::OpenPage {
            chip: chip.to_string(),
            chip_port,
            wanted,
        })
    }

    /// Closes the port of the page of the chip `chip`.
    pub fn close_page(&self, chip: &str) -> Result<(), String> {
        self.send(Command::ClosePage {
            chip: chip.to_string(),
        })
    }

    /// What SimF's phone shows: None until a chip's program has used Bluetooth.
    pub fn phone(&self) -> Option<View> {
        lock(&self.shared).phone.clone()
    }

    /// What the phone's serial line said since the last call.
    pub fn take_phone_line(&self) -> Vec<u8> {
        std::mem::take(&mut lock(&self.shared).phone_line)
    }

    /// Does `action` with the phone. What cannot be done comes back as a notice.
    pub fn phone_act(&self, action: Action) -> Result<(), String> {
        self.send(Command::Phone(action))
    }

    /// The chips whose programs use Wi-Fi, once the circuit is built, and how the network of
    /// each stands.
    pub fn networks(&self) -> Vec<ChipNetwork> {
        lock(&self.shared).networks.clone()
    }

    /// Holds the run.
    pub fn pause(&self) -> Result<(), String> {
        self.send(Command::Pause)
    }

    /// Goes on after a pause.
    pub fn resume(&self) -> Result<(), String> {
        self.send(Command::Resume)
    }

    /// Ends the run; its points so far stay to be taken.
    pub fn stop(&self) {
        let _ = self.send(Command::Stop);
    }

    /// How it is going.
    pub fn status(&self) -> Status {
        let shared = lock(&self.shared);
        Status {
            state: shared.state,
            time: shared.time,
            speed: shared.speed,
        }
    }

    /// The points, events and notices since the last call.
    pub fn take(&self) -> Output {
        std::mem::take(&mut lock(&self.shared).pending)
    }

    /// The events, screens and notices since the last call, leaving the points for a later
    /// [`take`](LiveJob::take): for a window that cannot use more points yet.
    pub fn take_all_but_points(&self) -> Output {
        let mut shared = lock(&self.shared);
        let points = std::mem::take(&mut shared.pending.points);
        let rest = std::mem::take(&mut shared.pending);
        shared.pending.points = points;
        rest
    }

    /// Why it ended, once it has (once: later calls give `None`).
    pub fn take_end(&self) -> Option<End> {
        lock(&self.shared).end.take()
    }

    /// The netlist's live parameters, once it is read.
    pub fn live_parameters(&self) -> Vec<LiveParameter> {
        lock(&self.shared).live.clone()
    }

    /// The names of the netlist's `uart()` sources, once it is read.
    pub fn uart_sources(&self) -> Vec<String> {
        lock(&self.shared).uarts.clone()
    }

    /// The chips with a computer on their USB Serial/JTAG (`XU1:chip`), once the circuit is
    /// built.
    pub fn usb_chips(&self) -> Vec<String> {
        lock(&self.shared).usb_chips.clone()
    }

    /// The netlist's notes (what compiled the firmware), once it is read.
    pub fn notes(&self) -> Vec<String> {
        lock(&self.shared).notes.clone()
    }

    /// The libraries each sketch it compiled used, by its source, once the netlist is
    /// read.
    pub fn libraries(&self) -> Vec<(PathBuf, Vec<Used>)> {
        lock(&self.shared).libraries.clone()
    }

    /// The simulator's warnings so far, in the order they came, each once: a start
    /// from power-on, or what its parts warned of as it ran; and what their networks had to
    /// say, such as an address outside that a program asked for.
    pub fn warnings(&self) -> Vec<String> {
        lock(&self.shared).warnings.clone()
    }

    /// The `.tran` stop time, which sets the run's time scale, once the netlist is read.
    pub fn time_scale(&self) -> Option<f64> {
        lock(&self.shared).scale
    }

    /// Whether it has ended.
    pub fn is_done(&self) -> bool {
        self.status().state == State::Ended
    }

    /// Stops it and waits for its thread.
    pub fn finish(mut self) {
        self.stop();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LiveJob {
    fn drop(&mut self) {
        // The thread ends at its next look at the commands.
        let _ = self.commands.send(Command::Stop);
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

fn said(panic: &Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown".into())
}

/// Why `netlist` cannot run live, if it cannot.
pub fn refusal(netlist: &Netlist) -> Option<String> {
    let one_tran = netlist.analyses.len() == 1
        && matches!(netlist.analyses[0].command, AnalysisCommand::Tran(_));
    if !one_tran {
        return Some(
            "Play needs one .tran command (its stop time sets the time scale) and no other analysis"
                .into(),
        );
    }
    if !netlist.steps.is_empty() {
        return Some(
            "Play cannot run .step lines: it is one run (Run for… or Run runs them)".into(),
        );
    }
    None
}

/// An ESP32-C3's port a computer types into.
const USB_PORT: &str = simf_esp32c3::SERIAL_LINES[0];

/// The names of `netlist`'s `uart()` sources.
fn uart_sources(netlist: &Netlist) -> Vec<String> {
    netlist
        .elements
        .iter()
        .filter(|e| match &e.kind {
            ElementKind::VoltageSource { value, .. } | ElementKind::CurrentSource { value, .. } => {
                value.uart.is_some()
            }
            _ => false,
        })
        .map(|e| e.name.clone())
        .collect()
}

/// When a run may be at: real time since it began, less time paused, and never more
/// than [`MAX_LEAD`] ahead of where it is.
#[derive(Debug)]
struct Pacer {
    /// A real time and the run time it allows.
    wall: f64,
    run: f64,
    paused: Option<f64>,
    /// (real, run) times of recent points, for the speed.
    samples: VecDeque<(f64, f64)>,
}

impl Pacer {
    fn new(now: f64, run: f64) -> Self {
        Self {
            wall: now,
            run,
            paused: None,
            samples: VecDeque::from([(now, run)]),
        }
    }

    /// The time the run may go to, `now`, with the run at `at`.
    fn allowed(&mut self, now: f64, at: f64) -> f64 {
        if self.paused.is_some() {
            return at;
        }
        let allowed = self.run + (now - self.wall);
        if allowed - at > MAX_LEAD {
            // Behind: from here on, real time again, with no catching up.
            self.run = at;
            self.wall = now - MAX_LEAD;
            return at + MAX_LEAD;
        }
        allowed
    }

    fn pause(&mut self, now: f64) {
        if self.paused.is_none() {
            self.paused = Some(now);
        }
    }

    fn resume(&mut self, now: f64, at: f64) {
        if let Some(since) = self.paused.take() {
            self.wall += now - since;
            self.samples.clear();
            self.samples.push_back((now, at));
        }
    }

    /// Notes the run at `at`, `now`; gives its speed over about the last second.
    fn speed(&mut self, now: f64, at: f64) -> Option<f64> {
        if self.paused.is_some() {
            return None;
        }
        self.samples.push_back((now, at));
        while self.samples.len() > 2 && now - self.samples[1].0 >= 1.0 {
            self.samples.pop_front();
        }
        let (wall, run) = *self.samples.front()?;
        (now - wall >= 0.5).then_some((at - run) / (now - wall))
    }
}

/// A chip with a radio, its network, and its page's port while it is open.
struct Net {
    chip: String,
    network: Network,
    gateway: Option<Gateway>,
}

impl Net {
    fn new(chip: &str) -> Net {
        Net {
            chip: chip.to_string(),
            network: Network::new(Settings::default()),
            gateway: None,
        }
    }

    fn is_busy(&self) -> bool {
        self.gateway.as_ref().is_some_and(Gateway::is_busy)
    }

    fn told(&self) -> ChipNetwork {
        ChipNetwork {
            chip: self.chip.clone(),
            network: self.network.status(),
            page: self.gateway.as_ref().map(Gateway::page),
        }
    }
}

fn net_of<'n>(nets: &'n mut [Net], chip: &str) -> Option<&'n mut Net> {
    nets.iter_mut().find(|n| n.chip.eq_ignore_ascii_case(chip))
}

struct Worker<'a> {
    shared: &'a Mutex<Shared>,
    clock: &'a dyn Clock,
    inbox: Receiver<Command>,
    /// Commands taken while waiting, not yet applied.
    waiting: VecDeque<Command>,
    nets: Vec<Net>,
    /// Near all of the circuit's chips.
    phone: Phone,
    pending_limit: usize,
}

/// What the commands of one look left to do.
enum Next {
    Go,
    Stop,
    /// A change ended the run: why.
    Ended(SimError),
}

impl Worker<'_> {
    fn run(&mut self, request: Request) -> End {
        let netlist = match simf_netlist::parse_with(&request.text, &request.dir, &request.options)
        {
            Ok(netlist) => netlist,
            Err(error) => return End::Parse(error),
        };
        if let Some(why) = refusal(&netlist) {
            return End::Refused(why);
        }
        {
            let mut shared = lock(self.shared);
            shared.live = netlist.live.clone();
            shared.uarts = uart_sources(&netlist);
            shared.notes = netlist.notes().to_vec();
            shared.libraries = super::worker::libraries_used(&netlist);
            shared.scale = netlist.transient().map(|spec| spec.tstop);
        }
        let mut sim = match prepare(&netlist, &request.settings) {
            Ok(sim) => sim,
            Err(error) => return End::Run(error),
        };
        lock(self.shared).usb_chips = (sim.circuit().subsystems().iter())
            .filter(|s| s.takes_bytes(USB_PORT).is_ok())
            .map(|s| s.name().to_string())
            .collect();
        self.nets = (sim.circuit().subsystems().iter())
            .filter(|s| s.takes_network().is_ok())
            .map(|s| Net::new(s.name()))
            .collect();
        self.share_networks();
        let line = netlist.analyses[0].line;
        let failed = |error| RunError::Analysis { line, error };
        let mut spec = netlist.transient().expect("checked: one .tran");
        spec.open_ended = true;
        let mut run = match sim.begin_transient(&spec) {
            Ok(run) => run,
            Err(error) => return End::Failed(failed(error)),
        };
        self.share_warnings(&sim);
        let mut pacer = Pacer::new(self.clock.seconds(), run.time());
        self.publish(&mut run, None, Vec::new());
        lock(self.shared).state = State::Running;
        // The end of the last frame typed into each serial line.
        let mut typed: HashMap<String, f64> = HashMap::new();
        loop {
            let mut notices = Vec::new();
            let next = self.commands(
                &netlist,
                &mut sim,
                &mut run,
                &mut pacer,
                &mut typed,
                &mut notices,
            );
            // Paused too: the browser waits, but its connections are taken.
            if !run.is_finished() {
                self.networks(&mut sim, &mut run, &mut notices);
            }
            if !notices.is_empty() || matches!(next, Next::Stop) {
                self.publish(&mut run, None, notices);
            }
            match next {
                // A command's change ended the run: the engine's reason.
                Next::Ended(error) => return End::Failed(failed(error)),
                Next::Stop => return End::Stopped,
                Next::Go => {}
            }
            if run.is_finished() {
                return End::Failed(failed(SimError::InvalidTransient(
                    "the run ended after a change".into(),
                )));
            }
            let now = self.clock.seconds();
            let allowed = pacer.allowed(now, run.time());
            let full = lock(self.shared).pending.values() >= self.pending_limit;
            if pacer.paused.is_some() || full || run.time() >= allowed {
                self.wait(IDLE);
                continue;
            }
            let busy = self.nets.iter().any(Net::is_busy) || self.phone.is_busy();
            let longest = if busy { PAGE_PIECE } else { f64::INFINITY };
            let until = allowed.min(run.time() + longest);
            let began = Instant::now();
            let result = sim.advance_while(&mut run, until, &mut || began.elapsed() < PIECE);
            self.share_warnings(&sim);
            let speed = pacer.speed(self.clock.seconds(), run.time());
            self.publish(&mut run, speed, Vec::new());
            match result {
                Ok(Progress::Running { .. }) => {}
                Ok(Progress::Finished) => {
                    return End::Crashed("the open-ended run finished by itself".into());
                }
                Err(error) => return End::Failed(failed(error)),
            }
        }
    }

    /// Gives the window the simulator's warnings, if it has new ones.
    fn share_warnings(&self, sim: &Simulator) {
        let warnings = sim.warnings();
        let mut shared = lock(self.shared);
        let known = shared.from_simulator;
        if known < warnings.len() {
            shared.warnings.extend_from_slice(&warnings[known..]);
            shared.from_simulator = warnings.len();
        }
    }

    /// Carries what the chips did on their networks, what the networks answer, and what
    /// their pages' browsers ask.
    fn networks(&mut self, sim: &mut Simulator, run: &mut TransientRun, notices: &mut Vec<String>) {
        if self.nets.is_empty() {
            return;
        }
        for event in run.take_network() {
            self.phone.hear(event.time, &event.what);
            let of = |n: &&mut Net| n.chip.eq_ignore_ascii_case(&event.part);
            if let Some(net) = self.nets.iter_mut().find(of) {
                net.network.hear(event.what);
            }
        }
        let now = run.time();
        for net in &mut self.nets {
            if let Some(gateway) = &mut net.gateway {
                gateway.poll(&mut net.network, now);
            }
            for input in net.network.poll(now) {
                if let Err(error) = sim.send_network(run, &net.chip, input, now) {
                    notices.push(error.to_string());
                }
            }
            for words in net.network.take_notices() {
                let words = format!("{}: {words}", net.chip);
                lock(self.shared).warnings.push(words);
            }
        }
        // Everything the phone sends reaches every chip: they are near each other.
        for input in self.phone.poll(now) {
            for net in &self.nets {
                if let Err(error) = sim.send_network(run, &net.chip, input.clone(), now) {
                    notices.push(error.to_string());
                }
            }
        }
        // (The window shows the last of them.)
        self.phone.take_notices();
        self.share_networks();
        if self.phone.awake() {
            let line = self.phone.take_line();
            let mut shared = lock(self.shared);
            shared.phone_line.extend(line);
            if shared.phone.as_ref() != Some(self.phone.view()) {
                shared.phone = Some(self.phone.view().clone());
            }
        }
    }

    fn share_networks(&self) {
        let now: Vec<ChipNetwork> = self.nets.iter().map(Net::told).collect();
        lock(self.shared).networks = now;
    }

    /// Waits up to `for_` for a command, keeping it for the next look.
    fn wait(&mut self, for_: Duration) {
        match self.inbox.recv_timeout(for_) {
            Ok(command) => self.waiting.push_back(command),
            Err(RecvTimeoutError::Timeout) => {}
            // The window is gone.
            Err(RecvTimeoutError::Disconnected) => self.waiting.push_back(Command::Stop),
        }
    }

    /// Applies the commands that have come.
    fn commands(
        &mut self,
        netlist: &Netlist,
        sim: &mut Simulator,
        run: &mut TransientRun,
        pacer: &mut Pacer,
        typed: &mut HashMap<String, f64>,
        notices: &mut Vec<String>,
    ) -> Next {
        loop {
            let command = match self.waiting.pop_front() {
                Some(command) => command,
                None => match self.inbox.try_recv() {
                    Ok(command) => command,
                    Err(TryRecvError::Empty) => return Next::Go,
                    Err(TryRecvError::Disconnected) => return Next::Stop,
                },
            };
            match command {
                Command::Stop => return Next::Stop,
                Command::Pause => {
                    pacer.pause(self.clock.seconds());
                    lock(self.shared).state = State::Paused;
                    lock(self.shared).speed = None;
                }
                Command::Resume => {
                    pacer.resume(self.clock.seconds(), run.time());
                    lock(self.shared).state = State::Running;
                }
                Command::Set { parameter, value } => {
                    let Some(live) = netlist.live_parameter(&parameter) else {
                        notices.push(format!("`{parameter}` is not a live parameter of this run"));
                        continue;
                    };
                    if let Err(error) = live.set(sim, run, value) {
                        if run.is_finished() {
                            return Next::Ended(error);
                        }
                        notices.push(error.to_string());
                    }
                }
                Command::Retune { source, settings } => {
                    if let Err(error) = sim.retune(run, &source, &settings) {
                        if run.is_finished() {
                            return Next::Ended(error);
                        }
                        notices.push(error.to_string());
                    }
                }
                Command::Phone(action) => {
                    if let Err(why) = self.phone.act(run.time(), action) {
                        notices.push(format!("The phone: {why}"));
                    }
                }
                Command::SetNetwork { chip, settings } => {
                    if let Some(net) = net_of(&mut self.nets, &chip) {
                        net.network.set(settings);
                    }
                }
                Command::OpenPage {
                    chip,
                    chip_port,
                    wanted,
                } => match net_of(&mut self.nets, &chip) {
                    None => notices.push(format!("the program of `{chip}` has no Wi-Fi")),
                    Some(net) => match &mut net.gateway {
                        Some(gateway) => gateway.chip_port = chip_port,
                        None => match Gateway::open(chip_port, wanted) {
                            Ok(gateway) => net.gateway = Some(gateway),
                            Err(e) => notices.push(format!(
                                "No port of this computer could be opened for the page: {e}"
                            )),
                        },
                    },
                },
                Command::ClosePage { chip } => {
                    if let Some(net) = net_of(&mut self.nets, &chip)
                        && let Some(gateway) = net.gateway.take()
                    {
                        gateway.close(&mut net.network);
                    }
                }
                Command::TypeUsb { chip, bytes } => {
                    if let Err(error) = sim.send_bytes(run, &chip, USB_PORT, &bytes) {
                        notices.push(error.to_string());
                    }
                }
                Command::Type {
                    source,
                    baud,
                    bytes,
                } => {
                    let Some(uart) = netlist.uart(&source) else {
                        notices.push(format!("`{source}` is not a uart() source of this run"));
                        continue;
                    };
                    let key = source.to_ascii_lowercase();
                    let after = typed.get(&key).copied().unwrap_or(0.0);
                    // Not before the netlist's own text has ended, at its own baud.
                    let start = after.max(run.time()).max(uart.text_end());
                    let line = match baud {
                        Some(baud) => uart.at_baud(f64::from(baud)),
                        None => Ok(uart.clone()),
                    };
                    let (points, end) = match line {
                        Ok(line) => line.frames(&bytes, start),
                        Err(why) => {
                            notices.push(why);
                            continue;
                        }
                    };
                    match sim.append_waveform(run, &source, &points) {
                        Ok(()) => {
                            typed.insert(key, end);
                        }
                        Err(error) => {
                            if run.is_finished() {
                                return Next::Ended(error);
                            }
                            notices.push(error.to_string());
                        }
                    }
                }
            }
        }
    }

    /// Hands the run's new points and events, and `notices`, to the window.
    fn publish(&self, run: &mut TransientRun, speed: Option<f64>, notices: Vec<String>) {
        let points = run.take_tape();
        let events = run.take_events();
        let screens = run.take_screens();
        let mut shared = lock(self.shared);
        shared.time = run.time();
        if speed.is_some() {
            shared.speed = speed;
        }
        if !points.is_empty() {
            shared.pending.append(points);
        }
        shared.pending.events.extend(events);
        shared.pending.screens.extend(screens);
        shared.pending.notices.extend(notices);
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::path::PathBuf;

    use simf_netlist::{ParseOptions, RunSettings};

    use super::*;

    fn request(text: &str, live: &[&str]) -> Request {
        Request {
            text: text.into(),
            dir: PathBuf::from("."),
            options: ParseOptions {
                live: live.iter().map(|s| s.to_string()).collect(),
                ..ParseOptions::default()
            },
            settings: RunSettings::default(),
        }
    }

    /// A potentiometer dividing 1 V (no capacitance: its wiper follows a change at
    /// once, with no integration error to wait for).
    const DIVIDER: &str =
        "divider\nV1 top 0 1\nX1 top w 0 potentiometer r=1k position=0.25\n.tran 0 10m\n";

    fn manual() -> Arc<ManualClock> {
        Arc::new(ManualClock::new())
    }

    /// Waits (in real time) until `ok` holds of the job's status.
    fn until(job: &LiveJob, ok: impl Fn(&Status) -> bool) -> Status {
        let start = Instant::now();
        loop {
            let status = job.status();
            if ok(&status) {
                return status;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "never: {status:?} {:?}",
                job.take_end()
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Lets the thread look at its commands and the clock a few times.
    fn settle() {
        std::thread::sleep(Duration::from_millis(60));
    }

    fn collect(job: &LiveJob, into: &mut Output) {
        let more = job.take();
        for points in more.points {
            match into.points.first_mut() {
                Some(first) => first.join(points),
                None => into.points.push(points),
            }
        }
        into.events.extend(more.events);
        into.notices.extend(more.notices);
    }

    fn signal<'a>(output: &'a Output, name: &str) -> Cow<'a, [f64]> {
        assert_eq!(output.points.len(), 1, "collected");
        let points = output.points[0].clone().into_recording();
        Cow::Owned(points.track(name).unwrap().values().into_owned())
    }

    fn times(output: &Output) -> Vec<f64> {
        assert_eq!(output.points.len(), 1, "collected");
        output.points[0].clone().into_recording().times().to_vec()
    }

    #[test]
    fn many_points_wait_in_several_lists_and_none_is_lost() {
        use simf_core::{AnalysisKind, Dataset, Recording, Signal, SignalKind};
        let piece = |from: usize| {
            let signal = |name: &str, kind| Signal {
                values: (from..from + 1000).map(|k| k as f64).collect(),
                ..Signal::new(name, kind)
            };
            let points = Dataset {
                analysis: AnalysisKind::Transient,
                axis: Some(signal("time", SignalKind::Time)),
                signals: vec![signal("V(a)", SignalKind::Voltage)],
                events: Vec::new(),
            };
            Recording::from_dataset(&points).unwrap().into()
        };
        let mut output = Output::default();
        for k in 0..100 {
            output.append(piece(1000 * k));
        }
        assert_eq!((output.len(), output.values()), (100_000, 200_000));
        assert!(output.points.len() > 2, "{}", output.points.len());
        let all = |of: &dyn Fn(&Recording) -> Vec<f64>| -> Vec<f64> {
            let pieces = output.points.iter().map(Tape::solved);
            pieces.flat_map(of).collect()
        };
        let expected: Vec<f64> = (0..100_000).map(f64::from).collect();
        assert_eq!(all(&|r| r.times().to_vec()), expected);
        assert_eq!(all(&|r| r.tracks()[0].values().to_vec()), expected);
    }

    #[test]
    fn a_run_never_passes_real_time_by_more_than_a_step() {
        let clock = manual();
        let job = LiveJob::start(request(DIVIDER, &[]), clock.clone());
        until(&job, |s| s.state == State::Running);
        // The clock at 0: the run stays at its initial point.
        settle();
        assert_eq!(job.status().time, 0.0);
        clock.set(1e-3);
        until(&job, |s| s.time >= 1e-3);
        settle();
        let mut all = Output::default();
        collect(&job, &mut all);
        let t = times(&all);
        let step = t[t.len() - 1] - t[t.len() - 2];
        assert!(job.status().time <= 1e-3 + step, "{}", job.status().time);
        // Times only rise.
        assert!(t.windows(2).all(|w| w[1] > w[0]));
        job.finish();
    }

    #[test]
    fn a_run_behind_real_time_does_not_race_to_catch_up() {
        let clock = manual();
        let job = LiveJob::start(request(DIVIDER, &[]), clock.clone());
        until(&job, |s| s.state == State::Running);
        // A whole second at once (the run was "slow"): it goes on at most MAX_LEAD.
        clock.set(1.0);
        until(&job, |s| s.time >= MAX_LEAD);
        settle();
        let time = job.status().time;
        assert!(time < MAX_LEAD + 1e-3, "{time}");
        // Then real time again from there.
        clock.advance(2e-3);
        until(&job, |s| s.time >= time + 2e-3 - 1e-9);
        settle();
        assert!(job.status().time < time + 2e-3 + 1e-3);
        job.finish();
    }

    /// The run may have been quiet, and its pieces long in its own time, when the circuit
    /// begins something that takes long to compute.
    #[test]
    fn a_command_does_not_wait_for_a_busy_stretch_to_end() {
        // Nothing for 100 ms, then 12 ns pulses: millions of them in the next 40 ms.
        let busy = "busy\nV1 a 0 PULSE(0 1 100m 1n 1n 5n 12n)\nR1 a b 1k\nC1 b 0 1p\n.tran 0 1\n";
        let clock = manual();
        let job = LiveJob::start(request(busy, &[]), clock.clone());
        until(&job, |s| s.state == State::Running);
        for ms in [30, 60, 99] {
            clock.set(f64::from(ms) * 1e-3);
            until(&job, |s| s.time >= f64::from(ms) * 1e-3 - 1e-9);
        }
        clock.set(140e-3);
        settle();
        let asked = Instant::now();
        job.stop();
        until(&job, |s| s.state == State::Ended);
        assert!(
            asked.elapsed() < Duration::from_secs(1),
            "{:?}",
            asked.elapsed()
        );
        assert!(job.status().time < 139e-3, "the stretch was too short");
    }

    #[test]
    fn a_pause_holds_the_run_and_its_time_does_not_count() {
        let clock = manual();
        let job = LiveJob::start(request(DIVIDER, &[]), clock.clone());
        until(&job, |s| s.state == State::Running);
        clock.set(1e-3);
        until(&job, |s| s.time >= 1e-3);
        job.pause().unwrap();
        until(&job, |s| s.state == State::Paused);
        let held = job.status().time;
        clock.set(5e-3);
        settle();
        assert_eq!(job.status().time, held);
        job.resume().unwrap();
        until(&job, |s| s.state == State::Running);
        // 1 ms of real time after the pause: about 2 ms of run time in all.
        clock.advance(1e-3);
        until(&job, |s| s.time >= 2e-3 - 1e-9);
        settle();
        assert!(job.status().time < 2.5e-3, "{}", job.status().time);
        job.finish();
    }

    #[test]
    fn a_knob_turned_during_the_run_changes_the_circuit_at_the_run_s_time() {
        let clock = manual();
        let job = LiveJob::start(request(DIVIDER, &["x1.position"]), clock.clone());
        until(&job, |s| s.state == State::Running);
        let live = job.live_parameters();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].initial, 0.25);
        clock.set(1e-3);
        until(&job, |s| s.time >= 1e-3);
        settle();
        let at = job.status().time;
        job.set("X1.position", 0.75).unwrap();
        clock.set(2e-3);
        until(&job, |s| s.time >= 2e-3);
        let mut all = Output::default();
        collect(&job, &mut all);
        let (t, out) = (times(&all), signal(&all, "V(w)"));
        for (&t, &v) in t.iter().zip(&*out) {
            let want = if t <= at { 0.25 } else { 0.75 };
            assert!((v - want).abs() < 1e-6, "{v} at {t}");
        }
        let event = all
            .events
            .iter()
            .find(|e| e.what.contains("position"))
            .unwrap();
        assert_eq!(event.time, at);
        assert_eq!(event.what, "X1:position = 0.75");
        // A value out of range, or a name that is not live, is said, and the run goes on.
        job.set("x1.position", 2.0).unwrap();
        job.set("x1.r", 5.0).unwrap();
        clock.set(3e-3);
        until(&job, |s| s.time >= 3e-3);
        settle();
        let mut more = Output::default();
        collect(&job, &mut more);
        assert_eq!(more.notices.len(), 2, "{:?}", more.notices);
        assert!(more.notices[0].contains("at most 1"), "{:?}", more.notices);
        assert!(
            more.notices[1].contains("not a live parameter"),
            "{:?}",
            more.notices
        );
        assert_eq!(job.status().state, State::Running);
        job.finish();
    }

    #[test]
    fn a_generator_retuned_during_the_run_goes_on_from_its_phase() {
        let text = "gen\nX1 a 0 signal_generator frequency=1k amplitude=2\nR1 a 0 1k\n\
                    .tran 0 10m\n";
        let clock = manual();
        let job = LiveJob::start(request(text, &[]), clock.clone());
        until(&job, |s| s.state == State::Running);
        clock.set(1.1e-3);
        until(&job, |s| s.time >= 1.1e-3);
        settle();
        let at = job.status().time;
        let mut settings = FunctionSettings {
            shape: simf_core::waveform::Shape::Sine,
            frequency: 2e3,
            amplitude: 2.0,
            offset: 0.0,
            duty: 0.5,
            symmetry: 0.5,
            rise: 10e-9,
        };
        job.retune("x1:out", &settings).unwrap();
        clock.set(3e-3);
        until(&job, |s| s.time >= 3e-3);
        let mut all = Output::default();
        collect(&job, &mut all);
        let (t, out) = (times(&all), signal(&all, "V(a)"));
        // The output relay's 1 µΩ against the 1 kΩ load.
        let tau = std::f64::consts::TAU;
        for (&t, &v) in t.iter().zip(&*out) {
            let cycle = if t <= at {
                1e3 * t
            } else {
                1e3 * at + 2e3 * (t - at)
            };
            let want = (tau * cycle).sin();
            assert!((v - want).abs() < 1e-6, "{v} at {t}: {want}");
        }
        assert!(
            t.iter().filter(|&&t| t > at).count() > 2 * 64,
            "the new step limit"
        );
        let event = all.events.iter().find(|e| e.what.contains("out")).unwrap();
        assert_eq!(event.time, at);
        assert_eq!(event.what, "X1:out = sine 2 kHz 2 Vpp offset 0 V");
        // A source that is not a generator's, or settings it cannot make, are said, and
        // the run goes on.
        job.retune("x1:relay", &settings).unwrap();
        settings.frequency = 0.0;
        job.retune("x1:out", &settings).unwrap();
        clock.set(4e-3);
        until(&job, |s| s.time >= 4e-3);
        settle();
        let mut more = Output::default();
        collect(&job, &mut more);
        assert_eq!(more.notices.len(), 2, "{:?}", more.notices);
        assert!(more.notices[1].contains("frequency"), "{:?}", more.notices);
        assert_eq!(job.status().state, State::Running);
        job.stop();
        until(&job, |s| s.state == State::Ended);
        assert!(job.retune("x1:out", &settings).is_err());
    }

    #[test]
    fn netlists_that_cannot_run_live_say_why() {
        for (text, needle) in [
            ("op\nV1 a 0 1\nR1 a 0 1k\n.op\n", "one .tran"),
            ("two\nV1 a 0 1\nR1 a 0 1k\n.op\n.tran 1m\n", "one .tran"),
            (
                "stepped\nV1 a 0 1\nR1 a 0 {r}\n.param r=1k\n.step param r list 1k 2k\n.tran 1m\n",
                ".step",
            ),
        ] {
            let job = LiveJob::start(request(text, &[]), manual());
            until(&job, |s| s.state == State::Ended);
            match job.take_end() {
                Some(End::Refused(why)) => assert!(why.contains(needle), "{why}"),
                other => panic!("{other:?}"),
            }
        }
        let job = LiveJob::start(request("bad\nR1 a 0\n.tran 1m\n", &[]), manual());
        until(&job, |s| s.state == State::Ended);
        assert!(matches!(job.take_end(), Some(End::Parse(e)) if e.line == 2));
    }

    #[test]
    fn bytes_typed_at_another_baud_wait_for_the_netlist_s_own_text() {
        // `A` (0x41) takes 1 ms at 10 kBd; `U` typed at once at 100 kBd goes after it.
        let text = "line\nV1 rx 0 uart(\"A\" baud=10k)\nR1 rx 0 1k\n.tran 0 2m\n";
        let clock = manual();
        let job = LiveJob::start(request(text, &[]), clock.clone());
        until(&job, |s| s.state == State::Running);
        job.type_bytes("V1", b"U", Some(100_000)).unwrap();
        settle();
        clock.set(2e-3);
        until(&job, |s| s.time >= 2e-3);
        job.stop();
        until(&job, |s| s.state == State::Ended);
        let output = job.take();
        assert_eq!(output.notices, Vec::<String>::new());
        let [points] = &output.points[..] else {
            panic!("one short list");
        };
        let points = points.clone().into_recording();
        let times = points.times();
        let v = points.track("V(rx)").unwrap().values();
        let falls: Vec<f64> = (1..v.len())
            .filter(|&k| v[k - 1] > 2.5 && v[k] <= 2.5)
            .map(|k| times[k])
            .collect();
        // `A`: its start bit, and after its bits 0 and 6. `U`: five, 20 µs apart.
        let want = [
            0.0, 0.2e-3, 0.8e-3, 1e-3, 1.02e-3, 1.04e-3, 1.06e-3, 1.08e-3,
        ];
        assert_eq!(falls.len(), want.len(), "{falls:?}");
        for (have, want) in falls.iter().zip(want) {
            assert!((have - want).abs() < 1e-6, "{falls:?}");
        }
    }

    #[test]
    fn after_the_end_commands_are_refused_and_the_points_stay() {
        let clock = manual();
        let job = LiveJob::start(request(DIVIDER, &[]), clock.clone());
        until(&job, |s| s.state == State::Running);
        clock.set(1e-3);
        until(&job, |s| s.time >= 1e-3);
        job.stop();
        until(&job, |s| s.state == State::Ended);
        assert!(matches!(job.take_end(), Some(End::Stopped)));
        assert!(job.take_end().is_none());
        let left = job.take();
        assert!(left.len() > 2, "{}", left.len());
        assert!(job.type_bytes("v1", b"x", None).is_err());
        assert!(job.set("x1.position", 0.5).is_err());
    }

    #[test]
    fn a_change_that_ends_the_run_says_why() {
        // Without `rmin`, the wiper at an end shorts V1: the run cannot go on.
        let text = "short\nV1 top 0 1\nX1 top w 0 potentiometer r=1k rmin=0 position=0.5\n\
                    R1 w 0 1k\n.tran 0 10m\n";
        let clock = manual();
        let job = LiveJob::start(request(text, &["x1.position"]), clock.clone());
        until(&job, |s| s.state == State::Running);
        clock.set(1e-3);
        until(&job, |s| s.time >= 1e-3);
        job.set("x1.position", 1.0).unwrap();
        clock.set(2e-3);
        until(&job, |s| s.state == State::Ended);
        match job.take_end() {
            Some(End::Failed(error)) => {
                let said = error.to_string();
                assert!(!said.contains("ended after a change"), "{said}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_failing_run_ends_with_its_points_kept() {
        // A source that has no value after 1 ms.
        let text = "blow\nB1 a 0 V=sqrt(1m-time)\nR1 a 0 1k\n.tran 0 2m\n";
        let clock = manual();
        let job = LiveJob::start(request(text, &[]), clock.clone());
        until(&job, |s| s.state != State::Starting);
        clock.set(2e-3);
        until(&job, |s| s.state == State::Ended);
        assert!(
            matches!(job.take_end(), Some(End::Failed(_))),
            "{:?}",
            job.status()
        );
        let output = job.take();
        assert!(output.len() > 2);
        assert!(times(&output).last().unwrap() < &1e-3);
    }

    #[test]
    fn a_window_that_can_use_no_points_yet_still_gets_the_rest() {
        let clock = manual();
        let job = LiveJob::start(request(DIVIDER, &["x1.position"]), clock.clone());
        until(&job, |s| s.state == State::Running);
        clock.set(1e-3);
        until(&job, |s| s.time >= 1e-3);
        job.set("nothing", 1.0).unwrap();
        settle();
        let rest = job.take_all_but_points();
        assert_eq!(rest.len(), 0);
        assert_eq!(rest.notices.len(), 1, "{:?}", rest.notices);
        // The points wait, from the first; the rest does not come twice.
        let later = job.take();
        assert_eq!(times(&later)[0], 0.0);
        assert!(*times(&later).last().unwrap() >= 1e-3);
        assert!(later.notices.is_empty());
        job.finish();
    }

    #[test]
    fn the_thread_keeps_no_points_and_waits_when_the_window_takes_none() {
        let clock = manual();
        // Values, not points: each point holds its time and every signal's value.
        let limit = 400;
        let job = LiveJob::start_with(request(DIVIDER, &[]), clock.clone(), limit);
        until(&job, |s| s.state == State::Running);
        clock.set(50e-3);
        // Nobody takes: the run waits with about the limit waiting.
        until(&job, |s| s.time > 0.0);
        settle();
        let time = job.status().time;
        // Not for the clock: it goes on, and the run does not.
        clock.advance(20e-3);
        settle();
        assert_eq!(job.status().time, time);
        let first = job.take();
        assert!(first.values() >= limit, "{}", first.values());
        assert!(first.len() < limit, "{}", first.len());
        assert_eq!(
            first.values(),
            first.len() * (first.points[0].solved().tracks().len() + 1)
        );
        // Taken: it goes on, and what comes next starts after what was taken.
        until(&job, |s| s.time > time);
        settle();
        let second = job.take();
        assert!(times(&second)[0] > *times(&first).last().unwrap());
        job.finish();
    }

    #[test]
    fn the_speed_is_run_time_over_real_time() {
        let mut pacer = Pacer::new(0.0, 0.0);
        assert_eq!(pacer.speed(0.2, 0.06), None);
        let speed = pacer.speed(1.0, 0.3).unwrap();
        assert!((speed - 0.3).abs() < 1e-12);
        // Over about the last second only.
        pacer.speed(2.0, 1.3);
        let speed = pacer.speed(3.0, 2.3).unwrap();
        assert!((speed - 1.0).abs() < 1e-12, "{speed}");
        pacer.pause(3.0);
        assert_eq!(pacer.speed(3.5, 2.3), None);
    }

    /// A program that is busy for 100 ms and takes 250 ms for that, and then waits for 200 ms:
    /// 300 ms in 300 ms, over and over.
    #[test]
    fn a_quiet_stretch_makes_up_for_a_busy_one() {
        let mut pacer = Pacer::new(0.0, 0.0);
        for k in 0..20 {
            let (wall, at) = (0.3 * f64::from(k), 0.3 * f64::from(k) + 0.1);
            assert!(pacer.allowed(wall + 0.1, at - 0.05) >= at - 1e-9);
            // (It takes no time to wait: the run is where the clock lets it be.)
            assert!((pacer.allowed(wall + 0.25, at) - (wall + 0.25)).abs() < 1e-9);
            assert!((pacer.allowed(wall + 0.3, at + 0.15) - (wall + 0.3)).abs() < 1e-9);
        }
    }

    #[test]
    fn time_paused_is_not_real_time_for_the_run() {
        let mut pacer = Pacer::new(0.0, 0.0);
        assert_eq!(pacer.allowed(1.0, 1.0), 1.0);
        pacer.pause(1.0);
        assert_eq!(pacer.allowed(5.0, 1.0), 1.0);
        pacer.resume(5.0, 1.0);
        assert!((pacer.allowed(5.01, 1.0) - 1.01).abs() < 1e-9);
        // Behind by more than MAX_LEAD: at most MAX_LEAD ahead of where it is.
        assert!((pacer.allowed(7.0, 1.5) - (1.5 + MAX_LEAD)).abs() < 1e-12);
        // Then real time from there, once the run has moved on.
        assert!((pacer.allowed(7.01, 1.53) - (1.5 + MAX_LEAD + 0.01)).abs() < 1e-9);
    }
}
