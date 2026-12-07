//! The Intel HEX loader: records, addresses, and every malformed file it refuses.

use simf_avr::{EEPROM_BYTES, FLASH_BYTES, Program, eeprom_from_hex};

/// A record with its checksum computed: `count address type data checksum`.
fn record(address: u16, kind: u8, data: &[u8]) -> String {
    let mut bytes = vec![data.len() as u8, (address >> 8) as u8, address as u8, kind];
    bytes.extend_from_slice(data);
    let sum = bytes.iter().fold(0u8, |s, &b| s.wrapping_add(b));
    bytes.push(sum.wrapping_neg());
    let mut line = String::from(":");
    for b in bytes {
        line += &format!("{b:02X}");
    }
    line
}

const EOF: &str = ":00000001FF";

fn error(text: &str) -> (usize, String) {
    let e = Program::from_hex(text).expect_err("the file should be refused");
    (e.line, e.reason)
}

#[test]
fn data_records_fill_the_flash_and_the_rest_reads_erased() {
    let text = format!(
        "{}\n{}\n{EOF}\n",
        record(0x0000, 0, &[0x0c, 0x94, 0x34, 0x00]),
        record(0x0010, 0, &[0xaa, 0x55]),
    );
    let program = Program::from_hex(&text).unwrap();
    let bytes = program.bytes();
    assert_eq!(bytes.len(), FLASH_BYTES);
    assert_eq!(&bytes[0..4], &[0x0c, 0x94, 0x34, 0x00]);
    assert_eq!(&bytes[0x10..0x12], &[0xaa, 0x55]);
    assert_eq!(bytes[4], 0xff);
    assert_eq!(bytes[FLASH_BYTES - 1], 0xff);
    // Words are little-endian: the first is 0x940c, a JMP.
    assert_eq!(program.word(0), 0x940c);
    assert_eq!(program.word(1), 0x0034);
}

#[test]
fn the_real_example_of_a_known_line_is_read() {
    // A line as avr-objcopy writes it, checksum included.
    let text = format!(":100000000C9434000C9446000C9446000C9446006A\n{EOF}\n");
    let program = Program::from_hex(&text).unwrap();
    assert_eq!(program.word(0), 0x940c);
    assert_eq!(program.word(1), 0x0034);
    assert_eq!(program.word(3), 0x0046);
}

#[test]
fn extended_addresses_move_the_records() {
    // Type 02: segment base × 16; type 04: upper 16 bits of a 32-bit address.
    let text = format!(
        "{}\n{}\n{}\n{}\n{EOF}\n",
        record(0, 2, &[0x01, 0x00]),
        record(0x0004, 0, &[0x11]),
        record(0, 4, &[0x00, 0x00]),
        record(0x0020, 0, &[0x22]),
    );
    let program = Program::from_hex(&text).unwrap();
    assert_eq!(program.bytes()[0x1004], 0x11);
    assert_eq!(program.bytes()[0x0020], 0x22);
}

#[test]
fn start_address_records_and_blank_lines_and_crlf_are_accepted() {
    let text = format!(
        "{}\r\n\r\n{}\r\n{}\r\n{EOF}\r\n\r\n",
        record(0, 0, &[0x01]),
        record(0, 3, &[0, 0, 0, 0]),
        record(0, 5, &[0, 0, 0, 0]),
    );
    assert!(Program::from_hex(&text).is_ok());
}

#[test]
fn a_bad_checksum_is_refused_with_its_line() {
    let good = record(0, 0, &[0x01, 0x02]);
    let bad = format!("{}00", &good[..good.len() - 2]);
    let (line, reason) = error(&format!("{good}\n{bad}\n{EOF}\n"));
    assert_eq!(line, 2);
    assert!(reason.contains("checksum"), "{reason}");
}

#[test]
fn malformed_lines_are_refused() {
    let cases: [(&str, &str); 5] = [
        ("100000000C94", "start with `:`"),
        (":10000000ZZ", "hexadecimal"),
        (":1000000", "even number"),
        (":0400000001020304F2FF", "4 data bytes"),
        (":0100000601F8", "record type 06"),
    ];
    for (bad, expected) in cases {
        let (line, reason) = error(&format!("{bad}\n{EOF}\n"));
        assert_eq!(line, 1, "{bad}");
        assert!(reason.contains(expected), "{bad}: {reason}");
    }
}

#[test]
fn data_past_the_end_of_flash_is_refused() {
    let text = format!(
        "{}\n{}\n{EOF}\n",
        record(0, 4, &[0x00, 0x00]),
        record(0x7fff, 0, &[0x01, 0x02]),
    );
    let (line, reason) = error(&text);
    assert_eq!(line, 2);
    assert!(reason.contains("past the end of flash"), "{reason}");
}

#[test]
fn two_records_writing_one_address_are_refused() {
    let text = format!(
        "{}\n{}\n{EOF}\n",
        record(0x0010, 0, &[0x01, 0x02]),
        record(0x0011, 0, &[0x03]),
    );
    let (line, reason) = error(&text);
    assert_eq!(line, 2);
    assert!(
        reason.contains("0x0011") && reason.contains("twice"),
        "{reason}"
    );
}

#[test]
fn a_file_without_an_end_of_file_record_is_refused() {
    let (line, reason) = error(&format!("{}\n", record(0, 0, &[1])));
    assert_eq!(line, 1);
    assert!(reason.contains("end-of-file"), "{reason}");
}

#[test]
fn a_record_after_the_end_of_file_record_is_refused() {
    let (line, reason) = error(&format!("{EOF}\n{}\n", record(0, 0, &[1])));
    assert_eq!(line, 2);
    assert!(reason.contains("after the end-of-file"), "{reason}");
}

#[test]
fn non_hexadecimal_characters_are_refused_not_a_crash() {
    // A multi-byte character, and a sign that a number parser would accept.
    for bad in [":0é0", ":+1000000FF"] {
        let (line, reason) = error(&format!("{bad}\n{EOF}\n"));
        assert_eq!(line, 1, "{bad}");
        assert!(reason.contains("hexadecimal"), "{bad}: {reason}");
    }
}

#[test]
fn an_extended_linear_address_above_64_kb_is_past_the_flash() {
    // Type 04 with 0x0001: the next record is at 0x10000, past the 32 KB of flash.
    let text = format!(
        "{}\n{}\n{EOF}\n",
        record(0, 4, &[0x00, 0x01]),
        record(0x0000, 0, &[0x01]),
    );
    let (line, reason) = error(&text);
    assert_eq!(line, 2);
    assert!(
        reason.contains("0x10000") && reason.contains("past the end of flash"),
        "{reason}"
    );
}

#[test]
fn an_eeprom_image_fills_1_kb_and_the_rest_reads_erased() {
    // As avr-objcopy writes a `.eep`: the EEPROM's section from address 0.
    let text = format!(
        "{}\n{}\n{EOF}\n",
        record(0x0000, 0, &[42, 7]),
        record(0x03fe, 0, &[0x12, 0x34]),
    );
    let bytes = eeprom_from_hex(&text).unwrap();
    assert_eq!(bytes.len(), EEPROM_BYTES);
    assert_eq!(EEPROM_BYTES, 1024);
    assert_eq!(&bytes[..3], &[42, 7, 0xff]);
    assert_eq!(&bytes[0x3fe..], &[0x12, 0x34]);
    // An empty image is all erased.
    let empty = eeprom_from_hex(&format!("{EOF}\n")).unwrap();
    assert!(empty.iter().all(|&b| b == 0xff));
}

#[test]
fn an_eeprom_image_past_1_kb_is_refused_with_its_line() {
    let text = format!(
        "{}\n{}\n{EOF}\n",
        record(0x0000, 0, &[1]),
        record(0x03ff, 0, &[1, 2]),
    );
    let e = eeprom_from_hex(&text).expect_err("past the EEPROM");
    assert_eq!(e.line, 2);
    assert!(
        e.reason.contains("0x0400") && e.reason.contains("past the end of the EEPROM"),
        "{}",
        e.reason
    );
    // The flash's checks hold for it too: a bad checksum, no end-of-file record.
    let e = eeprom_from_hex(":0100000001FF\n:00000001FF\n").expect_err("checksum");
    assert_eq!(e.line, 1);
    assert!(e.reason.contains("checksum"), "{}", e.reason);
    let e = eeprom_from_hex(&format!("{}\n", record(0, 0, &[1]))).expect_err("no end");
    assert!(e.reason.contains("end-of-file"), "{}", e.reason);
}

#[test]
fn an_extended_address_record_needs_two_data_bytes() {
    for kind in [2u8, 4] {
        let (line, reason) = error(&format!("{}\n{EOF}\n", record(0, kind, &[0x00])));
        assert_eq!(line, 1);
        assert!(reason.contains("2 data bytes"), "type {kind}: {reason}");
    }
}
