//! Bluetooth's half of the libraries: the controller's own functions (`btdm_...`) and the
//! way its host stack talks to it (`API_vhci_...`: HCI packets, as `esp_bt.h` documents
//! `esp_vhci_host_...`). What a packet does, [`crate::bluetooth`] says.
//!
//! The controller has a task of its own, as Espressif's: the interrupt wakes it, and it
//! hands the program each packet. ESP-IDF's open code for the ESP32 gives the controller a
//! queue for interrupts of a high level, which SimF's, of level 1, cannot use: there it
//! takes FreeRTOS's own functions, by their names.

use simf_mcu::Ticks;

use super::{
    AT_HANDLE, AT_NAME, Arg, Driver, Fault, Filled, Next, Op, Program, Then, call, read_word,
};
use crate::bluetooth::{Controller, Kind, Up};
use crate::os::{self, Interrupt, Os};

/// The function whose presence tells that the program has the controller.
pub(super) const INIT: &str = "btdm_controller_init";

/// The closed functions ESP-IDF v5.5.5's open code calls, beside those that start with
/// `btdm_` and `API_vhci`: SimF answers all of them with 0. (The open code has functions
/// that start like these, so each is named.)
pub(super) const OTHERS: [&str; 38] = [
    "advFilter_stack_enableDupExcListVsCmd",
    "adv_stack_enableClearLegacyAdvVsCmd",
    "arr_stack_enableMultiConnVsCmd",
    "ble_42_adv_funcs_reset",
    "ble_base_funcs_reset",
    "ble_cca_funcs_reset",
    "ble_con_funcs_reset",
    "ble_dtm_funcs_reset",
    "ble_enc_funcs_reset",
    "ble_ext_adv_funcs_reset",
    "ble_ext_scan_funcs_reset",
    "ble_init_funcs_reset",
    "ble_min_conn_interval_enable",
    "ble_scan_funcs_reset",
    "ble_txpwr_get",
    "ble_txpwr_set",
    "bredr_sco_datapath_set",
    "bredr_txpwr_get",
    "bredr_txpwr_set",
    "bt_stack_enableCoexVsCmd",
    "bt_stack_enableSecCtrlVsCmd",
    "chanSel_stack_enableSetCsaVsCmd",
    "config_ble_funcs_reset",
    "config_bt_funcs_reset",
    "config_btdm_funcs_reset",
    "esp_ble_scan_dupilcate_list_flush",
    "esp_bt_controller_shutdown",
    "r_btdm_vnd_offload_post",
    "r_btdm_vnd_offload_post_from_isr",
    "scan_stack_enableAdvFlowCtrlVsCmd",
    "sdk_config_extend_set_pll_track",
    "sdk_config_get_bt_pll_track_enable",
    "sdk_config_get_uart_flow_ctrl_enable",
    "sdk_config_set_bt_pll_track_enable",
    "sdk_config_set_uart_flow_ctrl_enable",
    "coex_pti_v2",
    ISR,
    "r_rwbtdm_isr",
];

/// Those of `btdm_` that the open code calls and that only set up the radio's sleep, its
/// amplifiers or its filter of repeated devices, which SimF's controller does not have:
/// answered with 0 and nothing else. Any other stops the run by its name.
const QUIET: [&str; 14] = [
    "btdm_aa_check_enhance_enable",
    "btdm_cca_feature_enable",
    "btdm_controller_enable_sleep",
    "btdm_controller_get_compile_version",
    "btdm_controller_get_sleep_mode",
    "btdm_controller_scan_duplicate_list_clear",
    "btdm_controller_set_sleep_mode",
    "btdm_in_wakeup_requesting_set",
    "btdm_rf_bb_init_phase2",
    "btdm_sleep_clock_sync",
    "btdm_vnd_offload_task_deregister",
    "btdm_vnd_offload_task_register",
    "btdm_wakeup_request",
    "btdm_controller_rom_data_init",
];
/// The ESP32-C3's interrupt handler: `_interrupt_alloc` takes only one in the memory for
/// instructions, where SimF has no address of its own.
pub(super) const ISR: &str = "r_rwbtdm_isr_wrapper_hack";

/// The functions of FreeRTOS SimF takes by name (see above), and the ROM's that routes an
/// interrupt.
pub(super) const KERNEL: [&str; 6] = [
    "xQueueGenericCreate",
    "xQueueGenericSendFromISR",
    "xQueueReceive",
    "vQueueDelete",
    "xt_set_interrupt_handler",
    "intr_matrix_set",
];

/// `OSI_MAGIC_VALUE` and `OSI_VERSION` (bt/controller/.../bt.c).
const MAGIC: u32 = 0xFADE_BEAD;

/// What differs between the chips.
#[derive(Debug, Clone, Copy)]
pub(super) struct Site {
    pub(super) kind: Kind,
    os: Os,
    /// The table's version, and the words where it and the magic number are.
    version: u32,
    version_at: u32,
    magic_at: u32,
    /// The argument of `btdm_controller_init` that has the settings.
    config: usize,
    /// Where `esp_bt_controller_config_t` has its task's stack size and priority, and the
    /// mode.
    pub(super) stack_at: u32,
    pub(super) priority_at: u32,
    pub(super) mode_at: u32,
    /// SimF's own addresses for the interrupt's handler (0: at [`ISR`]) and the task.
    pub(super) handler: u32,
    pub(super) task: u32,
}

pub(super) const ESP32: Site = Site {
    kind: Kind::Esp32,
    os: os::BLUETOOTH_ESP32,
    version: 0x0001_0005,
    version_at: 0,
    magic_at: 62,
    config: 1,
    stack_at: 0,
    priority_at: 2,
    mode_at: 20,
    handler: 0x4006_90C0,
    task: 0x4006_9100,
};

pub(super) const ESP32C3: Site = Site {
    kind: Kind::Esp32c3,
    os: os::BLUETOOTH_ESP32C3,
    version: 0x0001_000B,
    version_at: 1,
    magic_at: 0,
    config: 0,
    stack_at: 8,
    priority_at: 10,
    mode_at: 12,
    handler: 0,
    task: 0x4005_FFB0,
};

/// The CPU interrupt of the ESP32's, which ESP-IDF v5.5.5 leaves to Bluetooth on core 0: a
/// level interrupt of priority 1.
const INTERRUPT: u32 = 5;
const FOREVER: u32 = 0xffff_ffff;

/// A step of the controller's own.
#[derive(Debug, Clone, Copy)]
pub(super) enum Step {
    /// The queue its task waits on was made.
    Queue { stack: u32, priority: u32 },
    /// The task was made: its handle is in the frame.
    Task,
    /// It starts to wait for the interrupt.
    Wait,
    /// It hands over the first thing that waits, if any does.
    Work,
    /// The interrupt was given (the ESP32-C3's): its handle is in the frame.
    Allocated,
    /// Yield, if the interrupt woke a task (the frame's first word).
    Yield,
}

/// The controller of a program, and its state in the program.
#[derive(Debug, Clone)]
pub(super) struct Vhci {
    pub(super) site: Site,
    pub(super) controller: Controller,
    /// The table's address.
    osi: u32,
    mode: u8,
    task: u32,
    task_frame: u32,
    queue: u32,
    /// The interrupt's handle.
    interrupt: u32,
    /// Whether the interrupt woke the task since it last looked.
    told: bool,
    /// The host's callbacks: there is room for a packet, a packet for it.
    room: u32,
    receive: u32,
}

impl Vhci {
    pub(super) fn new(site: Site) -> Self {
        Vhci {
            site,
            controller: Controller::new(site.kind),
            osi: 0,
            mode: 0,
            task: 0,
            task_frame: 0,
            queue: 0,
            interrupt: 0,
            told: false,
            room: 0,
            receive: 0,
        }
    }

    /// A reset.
    pub(super) fn off(&mut self, now: Ticks) {
        self.controller.power_off(now);
        *self = Vhci {
            controller: self.controller.clone(),
            ..Vhci::new(self.site)
        };
    }

    /// When its interrupt has something to do.
    pub(super) fn next(&self) -> Option<Ticks> {
        if self.told || self.task == 0 {
            return None;
        }
        self.controller.next()
    }

    pub(super) fn receive(&self) -> u32 {
        self.receive
    }

    /// Word `n` of the table.
    fn word(&self, program: &impl Program, n: u32) -> u32 {
        match self.osi {
            0 => 0,
            osi => read_word(program, osi.wrapping_add(4 * n)).unwrap_or(0),
        }
    }

    pub(super) fn malloc(&self, program: &impl Program) -> u32 {
        self.word(program, self.site.os.malloc)
    }

    pub(super) fn free(&self, program: &impl Program) -> u32 {
        self.word(program, self.site.os.free)
    }
}

impl Driver {
    /// One of FreeRTOS's functions by its place in [`KERNEL`], on the ESP32; the table's on
    /// the ESP32-C3.
    fn queues(&self, program: &impl Program, k: usize, word: u32) -> u32 {
        match self.vhci.site.kind {
            Kind::Esp32 => self.functions.kernel[k],
            Kind::Esp32c3 => self.vhci.word(program, word),
        }
    }

    /// Whether `pc` is where SimF has the controller's interrupt handler.
    pub(super) fn is_vhci_handler(&self, pc: u32) -> bool {
        let own = match self.vhci.site.handler {
            0 => self.functions.isr,
            at => at,
        };
        pc == own && self.vhci.osi != 0
    }

    pub(super) fn is_vhci_task(&self, pc: u32) -> bool {
        pc == self.vhci.site.task && self.vhci.osi != 0
    }

    /// Tells the simulation's log what the controller did.
    pub(super) fn tell_log(&mut self, program: &mut impl Program) {
        for words in self.vhci.controller.take_said() {
            program.log(words);
        }
    }

    /// The controller's function `name`; `None` if it is none of its.
    pub(super) fn vhci_function(
        &mut self,
        program: &mut impl Program,
        now: Ticks,
        name: &str,
        a: [u32; 8],
        frame: u32,
    ) -> Option<Result<Next, Fault>> {
        let ours =
            name.starts_with("btdm_") || name.starts_with("API_vhci") || OTHERS.contains(&name);
        if !ours {
            return None;
        }
        let vhci = &mut self.vhci;
        let mut result = 0;
        let mut ops = Vec::new();
        match name {
            "btdm_osi_funcs_register" => {
                vhci.osi = a[0];
                let version = vhci.word(program, vhci.site.version_at);
                let magic = vhci.word(program, vhci.site.magic_at);
                if (version, magic) != (vhci.site.version, MAGIC) {
                    vhci.osi = 0;
                    return Some(Err(Fault::BluetoothVersion(version)));
                }
            }
            INIT => {
                let config = a[vhci.site.config];
                let byte = |at: u32| program.read(config.wrapping_add(at), 1).map_or(0, |b| b[0]);
                vhci.mode = byte(vhci.site.mode_at);
                let priority = byte(vhci.site.priority_at).into();
                let stack = [0, 1].map(|k| byte(vhci.site.stack_at + k));
                let stack = u16::from_le_bytes(stack).into();
                let create = self.queues(program, 0, self.vhci.site.os.queue_create);
                ops = vec![
                    call(create, &[1, 4, 0]),
                    Op::Then(Then::Bluetooth(Step::Queue { stack, priority })),
                ];
            }
            "btdm_controller_enable" => vhci.controller.turn(now, true),
            "btdm_controller_disable" => vhci.controller.turn(now, false),
            "btdm_controller_deinit" | "esp_bt_controller_shutdown" => {
                vhci.controller.turn(now, false);
                let (task, queue, interrupt) = (vhci.task, vhci.queue, vhci.interrupt);
                let os = vhci.site.os;
                if task != 0 {
                    let frame = vhci.task_frame;
                    self.calls.nests.remove(&frame);
                    if let Interrupt::Allocated { alloc, .. } = os.interrupt {
                        let release = self.vhci.word(program, alloc + 1);
                        ops.push(call(release, &[interrupt]));
                    }
                    let delete = self.vhci.word(program, os.task_delete);
                    ops.push(call(delete, &[task]));
                    let delete = self.queues(program, 3, os.queue_delete);
                    ops.push(call(delete, &[queue]));
                }
                // (The table stays: the memory of packets under way is given back by it.)
                self.vhci = Vhci {
                    osi: self.vhci.osi,
                    controller: self.vhci.controller.clone(),
                    ..Vhci::new(self.vhci.site)
                };
            }
            "btdm_controller_get_mode" => result = vhci.mode.into(),
            "btdm_controller_is_enabled" => result = vhci.controller.is_on().into(),
            // SimF's never sleeps, and takes any clock (`true`: the open code checks it).
            "btdm_power_state_active" | "btdm_lpclk_select_src" | "btdm_lpclk_set_div" => {
                result = 1;
            }
            // An empty text: a zero word of the table, if it has one.
            "btdm_controller_get_compile_version" if vhci.osi != 0 => {
                result = (0..62)
                    .find(|n| vhci.word(program, *n) == 0)
                    .map_or(0, |n| vhci.osi + 4 * n);
            }
            "API_vhci_host_check_send_available" => result = vhci.controller.is_on().into(),
            "API_vhci_host_send_packet" => {
                if let Some(packet) = program.read(a[0], a[1] & 0xffff) {
                    vhci.controller.host(now, &packet);
                }
            }
            "API_vhci_host_register_callback" => {
                vhci.room = read_word(program, a[0]).unwrap_or(0);
                vhci.receive = read_word(program, a[0].wrapping_add(4)).unwrap_or(0);
            }
            _ if QUIET.contains(&name) || OTHERS.contains(&name) => {}
            _ => return Some(Err(Fault::Function(name.to_string()))),
        }
        self.tell_log(program);
        Some(self.leave(program, now, result, ops, frame, false))
    }

    /// The controller's interrupt: it wakes the task.
    pub(super) fn vhci_interrupt(
        &mut self,
        program: &mut impl Program,
        now: Ticks,
        frame: u32,
    ) -> Result<Next, Fault> {
        self.vhci.controller.settle(now);
        self.vhci.told = true;
        let send = self.queues(program, 1, self.vhci.site.os.queue_send_from_isr);
        // The item: any word. The frame's first word: whether a task woke.
        let args = vec![Arg::Word(self.vhci.queue), Arg::Frame(4), Arg::Frame(0)];
        let ops = vec![
            Op::Call(send, args, Vec::new()),
            Op::Then(Then::Bluetooth(Step::Yield)),
        ];
        self.leave(program, now, 0, ops, frame, false)
    }

    /// The controller's task starts: it takes the interrupt, on the core it runs on.
    pub(super) fn vhci_task(
        &mut self,
        program: &mut impl Program,
        now: Ticks,
        frame: u32,
    ) -> Result<Next, Fault> {
        let site = self.vhci.site;
        let mut ops = Vec::new();
        match site.os.interrupt {
            Interrupt::Allocated { alloc, .. } => {
                let alloc = self.vhci.word(program, alloc);
                let args = vec![
                    Arg::Word(0),
                    Arg::Word(crate::RWBLE[1]),
                    Arg::Word(self.functions.isr),
                    Arg::Word(0),
                    Arg::Frame(AT_HANDLE),
                ];
                ops.push(Op::Call(alloc, args, Vec::new()));
                ops.push(Op::Then(Then::Bluetooth(Step::Allocated)));
            }
            Interrupt::Handled { on } => {
                let [.., handler, route] = self.functions.kernel;
                ops.push(call(route, &[0, crate::RWBLE[0], INTERRUPT]));
                ops.push(call(handler, &[INTERRUPT, site.handler, 0]));
                ops.push(call(self.vhci.word(program, on), &[1 << INTERRUPT]));
            }
            Interrupt::Routed { .. } => unreachable!("Wi-Fi's"),
        }
        ops.push(Op::Then(Then::Bluetooth(Step::Wait)));
        self.leave(program, now, 0, ops, frame, true)
    }

    pub(super) fn vhci_step(
        &mut self,
        program: &mut impl Program,
        now: Ticks,
        step: Step,
        given: u32,
        frame: u32,
    ) -> Vec<Op> {
        let then = |step| Op::Then(Then::Bluetooth(step));
        let os = self.vhci.site.os;
        match step {
            Step::Queue { stack, priority } => {
                self.vhci.queue = given;
                let create = self.vhci.word(program, os.task_create);
                let args = vec![
                    Arg::Word(self.vhci.site.task),
                    Arg::Frame(AT_NAME),
                    Arg::Word(stack),
                    Arg::Word(0),
                    Arg::Word(priority),
                    Arg::Frame(AT_HANDLE),
                    Arg::Word(0),
                ];
                let name = (AT_NAME, b"btController\0".to_vec());
                vec![Op::Call(create, args, vec![name]), then(Step::Task)]
            }
            Step::Task => {
                self.vhci.task = read_word(program, frame + AT_HANDLE).unwrap_or(0);
                Vec::new()
            }
            Step::Allocated => {
                self.vhci.interrupt = read_word(program, frame + AT_HANDLE).unwrap_or(0);
                let Interrupt::Allocated { on, .. } = os.interrupt else {
                    return Vec::new();
                };
                vec![call(self.vhci.word(program, on), &[self.vhci.interrupt])]
            }
            Step::Wait => {
                self.vhci.task_frame = frame;
                let receive = self.queues(program, 2, os.queue_recv);
                let queue = Arg::Word(self.vhci.queue);
                let args = vec![queue, Arg::Frame(0), Arg::Word(FOREVER)];
                vec![Op::Call(receive, args, Vec::new()), then(Step::Work)]
            }
            Step::Work => {
                self.vhci.told = false;
                self.vhci.controller.settle(now);
                let first = self.vhci.controller.take_first();
                self.tell_log(program);
                match first {
                    None => vec![then(Step::Wait)],
                    Some(Up::Room) => vec![call(self.vhci.room, &[]), then(Step::Work)],
                    Some(Up::Packet(_)) if self.vhci.receive == 0 => vec![then(Step::Work)],
                    Some(Up::Packet(packet)) => vec![
                        Op::Buffer(packet, Vec::new(), Filled::Hci),
                        then(Step::Work),
                    ],
                }
            }
            Step::Yield => {
                let woke = read_word(program, frame).unwrap_or(0) != 0;
                let yields = self.vhci.word(program, os.yield_from_isr);
                woke.then(|| call(yields, &[])).into_iter().collect()
            }
        }
    }
}
