; Follow: port B follows port D. Every pin of port B is an output (those an oscillator
; takes stay what the oscillator makes them), and a 4-cycle loop copies PIND to PORTB:
; IN (1), OUT (1), RJMP (2).
;
; Assembled with avr-gcc's binutils into follow.hex, for the netlist tests.
.include "m328p.inc"

    ldi r16, 0xff
    out DDRB, r16
loop:
    in r16, PIND
    out PORTB, r16
    rjmp loop
