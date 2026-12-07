; EEPROM: reads the EEPROM's byte 0 and shows it on port D, every pin an output.
;
; From the program's start: LDI, OUT DDRD (cycles 0, 1); EEARH and EEARL are 0 after a
; reset; SBI EECR, EERE (2 cycles, then the CPU halts 4: cycles 2–7), IN EEDR (8),
; OUT PORTD (9): port D shows the byte from cycle 10, tick T0 + 20.
;
; Assembled with avr-gcc's binutils into eeprom.hex, for the netlist tests.
.include "m328p.inc"
; I/O addresses (DS40002061B, Register Summary).
.equ EECR, 0x1f
.equ EEDR, 0x20

    ldi r16, 0xff
    out DDRD, r16
    sbi EECR, 0
    in r16, EEDR
    out PORTD, r16
loop:
    rjmp loop
