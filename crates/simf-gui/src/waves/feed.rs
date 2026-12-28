//! A live run's points on their way into the viewer's tables. The thread that draws the
//! window only adds them to the end of the tables. Thinning large ones, which reads every
//! value they hold, takes far longer than a frame may: other threads thin copies, while
//! the window goes on drawing the tables as they were.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use simf_core::Tape;

use super::load::{LIVE_POINTS, Plot, Run, SignalInfo, Strip};
use super::store::Table;

/// The numbers waiting at which no more should come: a quarter of those the tables hold at
/// most (each point has two).
const TOO_MANY: usize = LIVE_POINTS / 2;

/// A piece of a run with fewer stops than this is made ready at once: another thread would take
/// longer to begin.
const SMALL: usize = 64;

/// How many threads make pieces ready.
const HELPERS: usize = 4;

/// A piece being made ready.
#[derive(Debug)]
struct Coming {
    strip: Receiver<Result<Strip, String>>,
    /// How many numbers it holds.
    stored: usize,
}

/// What a helping thread is to do: make this piece ready and send it there.
type Work = (Tape, Arc<[SignalInfo]>, bool, Sender<Result<Strip, String>>);

/// The points not in the tables yet, and the thread that thins these.
#[derive(Debug, Default)]
pub(super) struct Feed {
    /// In time order.
    waiting: VecDeque<Coming>,
    /// The threads that make pieces ready take them from here; they end with it.
    helpers: Option<Sender<Work>>,
    /// The signals of the run.
    signals: Arc<[SignalInfo]>,
    /// The tables were thinned before: the run is long, or has many points.
    long: bool,
    /// Gives back the tables thinned, each with its place in the run.
    thinning: Option<JoinHandle<Vec<(usize, Table)>>>,
    /// The tables drawn before the last thinning: the next one uses their memory.
    old: Vec<Table>,
}

impl Feed {
    /// Points to add, after those that wait, to a run whose signals are `signals`.
    pub(super) fn push(&mut self, more: Tape, signals: &[SignalInfo]) {
        if *self.signals != *signals {
            self.signals = signals.into();
        }
        let (send, strip) = mpsc::channel();
        self.waiting.push_back(Coming {
            strip,
            stored: more.stored(),
        });
        // (Nobody hears of a piece whose run is gone.)
        if more.stops() < SMALL {
            let _ = send.send(Strip::new(signals, more, self.long));
        } else {
            let work = (more, Arc::clone(&self.signals), self.long, send);
            let _ = self.helpers.get_or_insert_with(helpers).send(work);
        }
    }

    /// Whether some points are not in the tables yet, or these are being thinned.
    pub(super) fn is_busy(&self) -> bool {
        self.thinning.is_some() || !self.waiting.is_empty()
    }

    /// Forgets the points that wait: there is nothing to add them to.
    pub(super) fn drop_all(&mut self) {
        self.waiting.clear();
        self.thinning = None;
    }

    /// Gives back the memory kept for the next thinning, and the threads: the run is over.
    pub(super) fn free(&mut self) {
        self.helpers = None;
        self.old = Vec::new();
    }

    #[cfg(test)]
    pub(super) fn keeps_memory(&self) -> bool {
        !self.old.is_empty()
    }

    /// Whether so many points wait that no more should be given for now.
    pub(super) fn is_full(&self) -> bool {
        self.waiting.iter().map(|more| more.stored).sum::<usize>() >= TOO_MANY
    }

    /// Adds the points that wait to the first run of `plot`, or leaves them if its tables are
    /// still being thinned; with `wait`, once they are.
    pub(super) fn settle(&mut self, plot: &mut Plot, wait: bool) -> Result<(), String> {
        let Some(run) = plot.runs.first_mut().filter(|run| run.is_live()) else {
            self.drop_all();
            return Err("no live run to add points to".into());
        };
        loop {
            if let Some(thread) = &self.thinning {
                if !wait && !thread.is_finished() {
                    return Ok(());
                }
                let thread = self.thinning.take().expect("just seen");
                let Ok(thinned) = thread.join() else {
                    // It would fail again on the same points: those that wait go, so that
                    // the run can end.
                    self.waiting.clear();
                    return Err("thinning the points failed (a bug)".into());
                };
                self.old.clear();
                for (k, mut new) in thinned {
                    let table = &mut run.tables_mut()[k];
                    // (Made for the same stretch, it cannot be made better.)
                    let turned = new.protected() != table.protected();
                    if turned && table.is_spoiled_in(&new) {
                        // The user looks at other old points since: thinned again, but for
                        // those.
                        self.old.push(new);
                    } else {
                        new.protect(table.protected());
                        self.old.push(std::mem::replace(table, new));
                    }
                }
            }
            loop {
                if let Some(most) = run.excess() {
                    self.long = true;
                    self.thinning = Some(thin(run, most, std::mem::take(&mut self.old)));
                    break;
                }
                let Some(next) = self.waiting.front() else {
                    return Ok(());
                };
                let strip = if wait {
                    next.strip.recv().map_err(|_| TryRecvError::Disconnected)
                } else {
                    next.strip.try_recv()
                };
                if let Err(TryRecvError::Empty) = strip {
                    return Ok(());
                }
                self.waiting.pop_front();
                let strip = strip.map_err(|_| "reading the points failed (a bug)")?;
                run.add(strip?)?;
            }
            if !wait {
                return Ok(());
            }
        }
    }
}

/// Starts the threads that make pieces ready. They end when what this gives is dropped.
fn helpers() -> Sender<Work> {
    let (send, work) = mpsc::channel::<Work>();
    let work = Arc::new(Mutex::new(work));
    for _ in 0..HELPERS {
        let work = Arc::clone(&work);
        std::thread::spawn(move || {
            loop {
                let next = work.lock().unwrap_or_else(PoisonError::into_inner).recv();
                let Ok((tape, signals, long, send)) = next else {
                    return;
                };
                let _ = send.send(Strip::new(&signals, tape, long));
            }
        });
    }
    send
}

/// Thins copies of the tables of `run` with more than `most` points, on threads of their own,
/// in the memory of the tables `old`.
fn thin(run: &mut Run, most: usize, old: Vec<Table>) -> JoinHandle<Vec<(usize, Table)>> {
    let mut old = old.into_iter();
    let mut copies = Vec::new();
    for (k, table) in run.tables_mut().iter_mut().enumerate() {
        if table.len() > most {
            table.set_budget(most);
            // (A copy shares the points: nothing is copied here.)
            copies.push((k, table.clone(), old.next()));
        }
    }
    std::thread::spawn(move || {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get() / 2);
        let each = copies.len().div_ceil(threads.clamp(1, 8)).max(1);
        std::thread::scope(|scope| {
            for share in copies.chunks_mut(each) {
                scope.spawn(|| {
                    for (_, table, old) in share {
                        table.thin_reusing(old.take());
                    }
                });
            }
        });
        copies.into_iter().map(|(k, table, _)| (k, table)).collect()
    })
}
