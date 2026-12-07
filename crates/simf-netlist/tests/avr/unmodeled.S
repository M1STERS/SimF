; Unmodeled: writes OSCCAL (the internal oscillator's calibration), which SimF does not
; model yet, twice, writes a reserved address, then blinks PB5 as blink.S does.
;
; From the program's start: LDI (1 cycle), STS OSCCAL at cycle 1, STS OSCCAL again at
; cycle 3, STS 0x0049 (a reserved address) at cycle 5, then SBI DDRB at cycle 7. The
; netlist tests expect one warning for the oscillator's calibration, at the first STS to
; OSCCAL, and one for the reserved address.
;
; Assembled with avr-gcc's binutils into unmodeled.hex, for the netlist tests.
.include "m328p.inc"
; Data address (DS40002061B, Register Summary).
.equ OSCCAL, 0x66

    ldi r16, 0x03
    sts OSCCAL, r16
    sts OSCCAL, r16
    sts 0x49, r16
    sbi DDRB, 5
loop:
    sbi PINB, 5
    ldi r24, lo8(3998)
    ldi r25, hi8(3998)
1:  sbiw r24, 1
    brne 1b
    nop
    nop
    nop
    rjmp loop
