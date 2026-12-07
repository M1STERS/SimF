; Blink: PB5 toggles every 16 000 cycles (1 ms at 16 MHz), so its period is 32 000
; cycles. SBI DDRB (2 cycles) makes PB5 an output, low; the first SBI PINB (2) then
; toggles it high, 4 cycles after the program starts.
;
; From one toggle's end to the next: LDI, LDI (2 cycles), the delay (4 a pass, 3 the
; last: 4 * 3998 - 1 = 15 991), three NOPs (3), RJMP (2) and SBI PINB (2): 16 000.
;
; Assembled with avr-gcc's binutils into blink.hex, for the netlist tests.
.include "m328p.inc"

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
