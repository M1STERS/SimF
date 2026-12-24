//! The ESP32-C3's address space (TRM v1.4 §3.3: Table 3.3-1 internal memory, Table 3.3-2
//! external memory, Table 3.3-3 peripherals). Addresses below 0x4000_0000 are on the
//! data bus, 0x4000_0000 to 0x4FFF_FFFF on the instruction bus, from 0x5000_0000 on both
//! (§3.3.1). Everything not listed is reserved ("not available to users", Figure 3.2-1).

/// A range of addresses, `start..end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    /// The first address.
    pub start: u32,
    /// One past the last address.
    pub end: u32,
}

impl Region {
    const fn new(start: u32, end: u32) -> Self {
        Region { start, end }
    }

    /// Whether `address` lies inside.
    pub fn contains(self, address: u32) -> bool {
        self.start <= address && address < self.end
    }

    /// The offset of `address` from the start, if inside.
    pub fn offset(self, address: u32) -> Option<u32> {
        self.contains(address).then(|| address - self.start)
    }

    /// Its size in bytes.
    pub fn len(self) -> u32 {
        self.end - self.start
    }

    /// Whether it is empty (none is).
    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
}

/// ROM0 and ROM1 on the instruction bus: the mask ROM's code (256 KB + 128 KB). SimF has
/// none of its contents; a call into it runs SimF's version of the function there.
pub const ROM_IBUS: Region = Region::new(0x4000_0000, 0x4006_0000);
/// ROM1 on the data bus (128 KB), the same words as ROM_IBUS's last 128 KB.
pub const ROM1_DBUS: Region = Region::new(0x3FF0_0000, 0x3FF2_0000);
/// SRAM0 (16 KB, instruction bus): the instruction cache, which "cannot be accessed by
/// the CPU" while it is one (§3.3.2), as it is after the bootloader.
pub const SRAM0: Region = Region::new(0x4037_C000, 0x4038_0000);
/// SRAM1 on the instruction bus (384 KB).
pub const SRAM1_IBUS: Region = Region::new(0x4038_0000, 0x403E_0000);
/// SRAM1 on the data bus: the same memory, in the same order.
pub const SRAM1_DBUS: Region = Region::new(0x3FC8_0000, 0x3FCE_0000);
/// RTC FAST memory (8 KB), on both buses.
pub const RTC_FAST: Region = Region::new(0x5000_0000, 0x5000_2000);
/// External flash through the cache on the instruction bus (8 MB).
pub const IROM: Region = Region::new(0x4200_0000, 0x4280_0000);
/// External flash through the cache on the data bus, read only (8 MB).
pub const DROM: Region = Region::new(0x3C00_0000, 0x3C80_0000);
/// The peripherals' registers (Table 3.3-3).
pub const PERIPHERALS: Region = Region::new(0x6000_0000, 0x600D_1000);

/// eFuse's registers, inside RTC_CNTL's 4 KB: not where Table 3.3-3 says (0x6001_A000) but
/// where programs find them (see `peripherals/efuse.rs`). The esp32c3 PAC 0.33's last is
/// DATE, at 0x1FC.
pub const EFUSE: Region = Region::new(0x6000_8800, 0x6000_8A00);

/// The modules of Table 3.3-3, each 4 KB from its base (the gaps are reserved).
const MODULES: &[(u32, &str)] = &[
    (0x6000_0000, "UART0"),
    (0x6000_2000, "SPI1"),
    (0x6000_3000, "SPI0"),
    (0x6000_4000, "GPIO"),
    (0x6000_8000, "Low-Power Management (RTC_CNTL)"),
    (0x6000_9000, "IO MUX"),
    (0x6001_0000, "UART1"),
    (0x6001_3000, "I2C"),
    (0x6001_4000, "UHCI0"),
    (0x6001_6000, "Remote Control (RMT)"),
    (0x6001_9000, "LED PWM (LEDC)"),
    (
        0x6001_A000,
        "eFuse as the TRM places it (programs use 0x60008800)",
    ),
    (0x6001_F000, "Timer Group 0"),
    (0x6002_0000, "Timer Group 1"),
    (0x6002_3000, "System Timer"),
    (0x6002_4000, "SPI2"),
    (0x6002_6000, "SYSCON (APB_CTRL)"),
    (0x6002_B000, "TWAI"),
    (0x6002_D000, "I2S"),
    (0x6003_A000, "AES"),
    (0x6003_B000, "SHA"),
    (0x6003_C000, "RSA"),
    (0x6003_D000, "Digital Signature"),
    (0x6003_E000, "HMAC"),
    (0x6003_F000, "GDMA"),
    (0x6004_0000, "ADC Controller"),
    (0x6004_3000, "USB Serial/JTAG"),
    (0x600C_0000, "System Registers"),
    (0x600C_1000, "PMS Registers"),
    (0x600C_2000, "Interrupt Matrix"),
    (0x600C_C000, "External Memory Encryption and Decryption"),
    (0x600C_E000, "Assist Debug"),
    (0x600D_0000, "World Controller"),
];

/// The name of the peripheral whose registers include `address` (Table 3.3-3), `None` in
/// a reserved slot; [`EFUSE`] where programs find it.
pub fn peripheral(address: u32) -> Option<&'static str> {
    if !PERIPHERALS.contains(address) {
        return None;
    }
    if EFUSE.contains(address) {
        return Some("eFuse");
    }
    let base = address & !0xfff;
    MODULES
        .iter()
        .find(|(start, _)| *start == base)
        .map(|(_, name)| *name)
}
