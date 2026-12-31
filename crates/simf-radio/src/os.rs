//! What a program's libraries give Espressif's closed ones to work with FreeRTOS: a table
//! of the program's functions, laid out as ESP-IDF v5.5.5's open code writes it
//! (`wifi_osi_funcs_t` in esp_wifi/include/esp_private/wifi_os_adapter.h, `osi_funcs_t` in
//! bt/controller/esp32/bt.c and bt/controller/esp32c3/bt.c).

/// Where a table has the functions SimF uses, by its words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Os {
    /// (core, source, interrupt, priority) and (interrupt, handler, argument), or
    /// (core, source, handler, argument, where to put its handle).
    pub(crate) interrupt: Interrupt,
    pub(crate) yield_from_isr: u32,
    pub(crate) queue_create: u32,
    pub(crate) queue_delete: u32,
    pub(crate) queue_send: u32,
    pub(crate) queue_send_from_isr: u32,
    pub(crate) queue_recv: u32,
    pub(crate) task_create: u32,
    pub(crate) task_delete: u32,
    pub(crate) malloc: u32,
    pub(crate) free: u32,
}

/// How a table lets SimF have an interrupt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Interrupt {
    /// Wi-Fi's: `_set_intr` routes a source, `_set_isr` gives the handler, `_ints_on` lets
    /// it in.
    Routed { route: u32, handler: u32, on: u32 },
    /// The ESP32's Bluetooth: `_ints_on` alone. The closed code routes its source by
    /// itself, and `_set_isr` is for interrupts of a high level: see
    /// [`vhci`](crate::driver).
    Handled { on: u32 },
    /// The ESP32-C3's Bluetooth: `_interrupt_alloc` does it all, `_interrupt_enable` lets
    /// it in.
    Allocated { alloc: u32, on: u32 },
}

/// `wifi_osi_funcs_t`, the same in both chips up to here.
pub(crate) const WIFI: Os = Os {
    interrupt: Interrupt::Routed {
        route: 2,
        handler: 4,
        on: 5,
    },
    yield_from_isr: 12,
    queue_create: 23,
    queue_delete: 24,
    queue_send: 25,
    queue_send_from_isr: 26,
    queue_recv: 29,
    task_create: 36,
    task_delete: 38,
    malloc: 43,
    free: 44,
};
/// `_event_post`.
pub(crate) const EVENT_POST: u32 = 45;

/// The ESP32's Bluetooth.
pub(crate) const BLUETOOTH_ESP32: Os = Os {
    interrupt: Interrupt::Handled { on: 2 },
    yield_from_isr: 6,
    queue_create: 17,
    queue_delete: 18,
    queue_send: 19,
    queue_send_from_isr: 20,
    queue_recv: 21,
    task_create: 23,
    task_delete: 24,
    malloc: 28,
    free: 29,
};

/// The ESP32-C3's.
pub(crate) const BLUETOOTH_ESP32C3: Os = Os {
    interrupt: Interrupt::Allocated { alloc: 2, on: 51 },
    yield_from_isr: 8,
    queue_create: 19,
    queue_delete: 20,
    queue_send: 21,
    queue_send_from_isr: 22,
    queue_recv: 23,
    task_create: 25,
    task_delete: 26,
    malloc: 30,
    free: 31,
};
