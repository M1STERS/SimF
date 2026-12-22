//! What the timer groups' watchdogs and the RTC watchdog share (TRM v1.4 §12.2.2): four
//! stages, counted in the cycles of the watchdog's clock after its prescaler. The
//! running stage ends when its count reaches its hold: its action is taken, the next
//! stage (after stage 3, stage 0) starts from a count of 0 (§12.2.2.1–2). A stage whose
//! action is off ends so too, with no effect (the TRM makes no exception for it). A feed
//! starts stage 0 from 0 (§12.2.2.1); so does EN set (an assumption: the TRM does not
//! say). The prescaler counts only while the watchdog counts and keeps its
//! count across stages and feeds (an assumption, as T0's; only DIVCNT_RST clears it).
//! A hold of 0 counts as 1 (an assumption: the TRM does not say, and a stage of no
//! cycles would end at once forever). A hold set at or below the count the running stage
//! has made is never reached: that stage goes on until a feed (an assumption: the TRM
//! does not say).

/// A stage's action (Registers 11.10, 9.31): 0 off; 1 an interrupt; 2 a CPU reset; 3 a
/// core reset; and, for the RTC watchdog, 4 a system reset.
pub(super) type Action = u8;

#[derive(Debug, Clone)]
pub(super) struct Stages {
    /// What is in effect: each stage's action and hold, and the prescaler's divisor.
    pub(super) actions: [Action; 4],
    pub(super) holds: [u64; 4],
    pub(super) prescale: u64,
    /// EN, and whether its clock runs.
    enabled: bool,
    clocked: bool,
    stage: usize,
    /// The clock's edges by the base, and the stage's count and the prescaler's there.
    base_edge: u64,
    counted: u64,
    pre: u64,
}

impl Stages {
    pub(super) fn new(actions: [Action; 4], holds: [u64; 4], prescale: u64) -> Self {
        Stages {
            actions,
            holds,
            prescale,
            enabled: false,
            clocked: true,
            stage: 0,
            base_edge: 0,
            counted: 0,
            pre: 0,
        }
    }

    /// Whether it counts: enabled, its clock running.
    pub(super) fn on(&self) -> bool {
        self.enabled && self.clocked
    }

    /// Moves the base to the clock's `edge`, counting what came before.
    pub(super) fn rebase(&mut self, edge: u64) {
        if self.on() {
            let n = edge - self.base_edge + self.pre;
            self.counted += n / self.prescale;
            self.pre = n % self.prescale;
        }
        self.base_edge = edge;
    }

    /// Takes a new clock whose edges number `edge` now (after [`Stages::rebase`] on the
    /// old one).
    pub(super) fn reorigin(&mut self, edge: u64) {
        self.base_edge = edge;
    }

    /// A new prescaler, from the base (after [`Stages::rebase`]).
    pub(super) fn set_prescale(&mut self, prescale: u64) {
        self.prescale = prescale;
        self.pre = self.pre.min(prescale - 1);
    }

    /// DIVCNT_RST: the prescaler's count cleared at the base.
    pub(super) fn clear_prescaler(&mut self) {
        self.pre = 0;
    }

    /// EN at the base: setting it begins stage 0 from 0.
    pub(super) fn set_enabled(&mut self, enabled: bool) {
        if enabled && !self.enabled {
            self.stage = 0;
            self.counted = 0;
        }
        self.enabled = enabled;
    }

    /// Its clock started or stopped at the base: the count pauses.
    pub(super) fn set_clocked(&mut self, clocked: bool) {
        self.clocked = clocked;
    }

    /// A feed at the base: stage 0 from 0.
    pub(super) fn feed(&mut self) {
        self.stage = 0;
        self.counted = 0;
    }

    fn hold(&self) -> u64 {
        self.holds[self.stage].max(1)
    }

    /// The clock's edge the running stage ends at, if it ends.
    pub(super) fn end_edge(&self) -> Option<u64> {
        let hold = self.hold();
        if !self.on() || self.counted >= hold {
            return None;
        }
        Some(self.base_edge + (hold - self.counted) * self.prescale - self.pre)
    }

    /// The running stage ends at the clock's `edge` (its [`Stages::end_edge`]): the next
    /// starts, and the ended stage's action is returned.
    pub(super) fn end(&mut self, edge: u64) -> Action {
        self.rebase(edge);
        let action = self.actions[self.stage];
        self.stage = (self.stage + 1) % 4;
        self.counted = 0;
        action
    }
}
