; ATmega328P definitions for the programs of SimF's netlist tests, from the
; datasheet's register summary (DS40002061B): `.include "m328p.inc"`.

; I/O addresses, for IN, OUT, SBI, CBI, SBIC and SBIS.
.equ PINB, 0x03
.equ DDRB, 0x04
.equ PORTB, 0x05
.equ PINC, 0x06
.equ DDRC, 0x07
.equ PORTC, 0x08
.equ PIND, 0x09
.equ DDRD, 0x0a
.equ PORTD, 0x0b
.equ TIFR0, 0x15
.equ TIFR1, 0x16
.equ TIFR2, 0x17
.equ PCIFR, 0x1b
.equ EIFR, 0x1c
.equ EIMSK, 0x1d
.equ GPIOR0, 0x1e
.equ GTCCR, 0x23
.equ TCCR0A, 0x24
.equ TCCR0B, 0x25
.equ TCNT0, 0x26
.equ OCR0A, 0x27
.equ OCR0B, 0x28
.equ GPIOR1, 0x2a
.equ GPIOR2, 0x2b
.equ SMCR, 0x33
.equ MCUCR, 0x35
.equ SPL, 0x3d
.equ SPH, 0x3e
.equ SREG, 0x3f

; Data addresses, for LDS, STS and the pointer instructions: an I/O register's is its
; I/O address plus 0x20; the extended I/O registers have only this one.
.equ IO, 0x20
.equ PCICR, 0x68
.equ EICRA, 0x69
.equ PCMSK0, 0x6b
.equ PCMSK1, 0x6c
.equ PCMSK2, 0x6d
.equ TIMSK0, 0x6e
.equ TIMSK1, 0x6f
.equ TIMSK2, 0x70
.equ TCCR1A, 0x80
.equ TCCR1B, 0x81
.equ TCCR1C, 0x82
.equ TCNT1L, 0x84
.equ TCNT1H, 0x85
.equ ICR1L, 0x86
.equ ICR1H, 0x87
.equ OCR1AL, 0x88
.equ OCR1AH, 0x89
.equ OCR1BL, 0x8a
.equ OCR1BH, 0x8b
.equ TCCR2A, 0xb0
.equ TCCR2B, 0xb1
.equ TCNT2, 0xb2
.equ OCR2A, 0xb3
.equ OCR2B, 0xb4
.equ RAMSTART, 0x0100
.equ RAMEND, 0x08ff

; Bits.
.equ PUD, 4         ; MCUCR: every pull-up off
.equ SE, 0          ; SMCR: SLEEP sleeps
.equ PSRSYNC, 0     ; GTCCR: resets the prescaler of Timer0 and Timer1
.equ PSRASY, 1      ; GTCCR: resets Timer2's prescaler

; The end of a program: SE set, interrupts off, SLEEP, which stops the run. Uses r16.
.macro stop
    ldi r16, 1 << SE
    out SMCR, r16
    cli
    sleep
.endm
