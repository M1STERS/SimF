; SPI SLAVE in the mode the circuit sets: CPHA from PD2, CPOL from PD3 (read once at
; the start), MSB first, MISO (PB4) an output. It loads 0xA5 into SPDR and then does
; nothing: the SPI's one shift register sends back each byte it received (§19.2), so
; a master reads 0xA5 and then each of its bytes one byte late.
;
; Assembled with avr-gcc's binutils into spislave.hex, for the netlist tests.
.include "m328p.inc"
; SPI's registers, I/O addresses (DS40002061B, Register Summary), and SPCR's bits.
.equ SPCR, 0x2c
.equ SPDR, 0x2e
.equ SPE, 6
.equ CPOL, 3
.equ CPHA, 2

    ldi r16, RAMEND & 0xff
    out SPL, r16
    ldi r16, RAMEND >> 8
    out SPH, r16
    ldi r16, 1 << 4
    out DDRB, r16
    ldi r16, 1 << SPE
    sbic PIND, 2
    ori r16, 1 << CPHA
    sbic PIND, 3
    ori r16, 1 << CPOL
    out SPCR, r16
    ldi r16, 0xa5
    out SPDR, r16
idle:
    rjmp idle
