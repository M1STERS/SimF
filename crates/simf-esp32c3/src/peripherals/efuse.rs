//! eFuse's read registers (TRM v1.4 chapter 4, Registers 4.12–4.95, 0x2C to 0x178):
//! what the controller loads at boot (§4.3.3), read only. SimF's image is blank but for
//! the analog converters' calibration (below), the MAC address ([`Options::mac`](super::Options)) and the chip's revision, v0.4
//! (SimF's choice; esp-hal accepts any, its minimum being v0.0). The TRM does not place the
//! revision; esp-hal 1.2.3's fields do (efuse/esp32c3/fields.rs): WAFER_VERSION_MINOR_LO
//! is block 1's bits 114–116, MINOR_HI bit 183, MAJOR bits 184–185. The control
//! registers (programming, reading again) are not modeled.
//!
//! **The converters' calibration** (ESP-IDF v5.5.5, `esp_efuse_table.csv` and
//! `esp_efuse_rtc_calib.c` of `components/efuse/esp32c3`): BLK_VERSION_MAJOR, block 2's
//! bits 128–129, is 1, which says that the chip was calibrated in the factory. What the
//! factory measured is each field's distance from a nominal value: SimF's are 0, and its
//! converters ([`super::adc`]) are those of the nominal chip.
//!
//! **Its address** is 0x6000_8800, in RTC_CNTL's page: there Espressif's own header has it
//! (ESP-IDF's `soc/esp32c3/register/soc/reg_base.h`, DR_REG_EFUSE_BASE), and the esp32c3
//! PAC 0.33 that esp-hal uses. The TRM v1.4's Table 3.3-3 says 0x6001_A000, where SimF
//! models nothing.

use crate::map::EFUSE;

const FIRST: u32 = 0x2C;
const LAST: u32 = 0x178;
const RD_REPEAT_DATA1: u32 = 0x34;
const WORDS: usize = ((LAST - FIRST) / 4 + 1) as usize;

/// Block 1 starts at RD_MAC_SPI_SYS_0 (0x44).
const BLOCK1: usize = ((0x44 - FIRST) / 4) as usize;
/// v0.4: WAFER_VERSION_MINOR 4 in its low bits, block 1's bits 116:114 (word 3's 20:18).
const MINOR_LO: (usize, u32) = (BLOCK1 + 3, 18);
const MINOR: u32 = 4;
/// Block 2 starts at RD_SYS_PART1_DATA0 (0x5C); BLK_VERSION_MAJOR is in its word 4.
const CALIBRATED: usize = ((0x5C - FIRST) / 4 + 4) as usize;

#[derive(Debug, Clone)]
pub(crate) struct Efuse {
    image: [u32; WORDS],
}

impl Efuse {
    pub(crate) fn new(mac: [u8; 6]) -> Self {
        let mut image = [0; WORDS];
        // Stored from its last byte, as esp-hal's base_mac_address reads it: MAC_0 holds
        // bytes 5..2, MAC_1's bits 15:0 bytes 1..0.
        image[BLOCK1] = u32::from_le_bytes([mac[5], mac[4], mac[3], mac[2]]);
        image[BLOCK1 + 1] = u32::from(u16::from_le_bytes([mac[1], mac[0]]));
        image[MINOR_LO.0] |= MINOR << MINOR_LO.1;
        image[CALIBRATED] = 1;
        Efuse { image }
    }

    /// The address [`Efuse::new`] was given.
    pub(crate) fn mac(&self) -> [u8; 6] {
        let [e, d, c, b] = self.image[BLOCK1].to_le_bytes();
        let [f, a, ..] = self.image[BLOCK1 + 1].to_le_bytes();
        [a, f, b, c, d, e]
    }

    /// EFUSE_WDT_DELAY_SEL: RD_REPEAT_DATA1's bits 17:16 (Register 4.14).
    pub(crate) fn wdt_delay_sel(&self) -> u32 {
        self.image[((RD_REPEAT_DATA1 - FIRST) / 4) as usize] >> 16 & 3
    }

    /// The register at the address `word`.
    pub(crate) fn read(&self, word: u32) -> Option<u32> {
        let offset = EFUSE.offset(word)?;
        (FIRST..=LAST)
            .contains(&offset)
            .then(|| self.image[((offset - FIRST) / 4) as usize])
    }
}
