; Buttons: a falling edge on PD2 (INT0) toggles PB0, and a change of PD3 (PCINT19, the
; pin change interrupt of port D) toggles PB1. Between them the chip sleeps in Idle.
;
; Each interrupt wakes the chip and toggles its pin with SBI PINB (2 cycles) as the
; first instruction of its routine.
;
; Assembled with avr-gcc's binutils into buttons.hex, for the netlist tests.
.include "m328p.inc"

; The vector table, two words a vector: RESET, INT0, then PCINT2 (the sixth vector).
    jmp main
    jmp isr_int0
    .org 5 * 4
    jmp isr_pcint2
    .org 26 * 4

main:
    ldi r16, 0x03
    out DDRB, r16               ; PB0 and PB1 outputs, low
    ldi r16, 0b10
    sts EICRA, r16              ; INT0 on falling edges
    ldi r16, 1 << 0
    out EIMSK, r16              ; INT0 on
    ldi r16, 1 << 2
    sts PCICR, r16              ; the pin change interrupt of port D on
    ldi r16, 1 << 3
    sts PCMSK2, r16             ; for PD3 (PCINT19) alone
    ldi r16, 1 << SE
    out SMCR, r16               ; SLEEP sleeps, in Idle (SM2:0 = 000)
    sei
loop:
    sleep
    rjmp loop

isr_int0:
    sbi PINB, 0
    reti

isr_pcint2:
    sbi PINB, 1
    reti
