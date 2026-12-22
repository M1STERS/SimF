; TWI SLAVE at 0x42, for the C3's I2C master: stores the bytes a master writes (from
; the start of its buffer at each SLA+W) and gives back, when read, each stored byte
; plus 1 (from the start at each SLA+R). Before taking each data byte it waits about
; 25 µs, holding SCL low (TWINT set, §22.5.5): the master's clock is stretched. Any
; other status is acknowledged and the slave goes on listening; a bus error (0x00)
; is left with TWSTO, as §22.9.5 says.
;
; Assembled with avr-gcc's binutils into twislave.hex, for the netlist tests.
.include "m328p.inc"
; TWI's registers, data addresses (DS40002061B, Register Summary), and TWCR's bits.
.equ TWSR, 0xb9
.equ TWAR, 0xba
.equ TWDR, 0xbb
.equ TWCR, 0xbc
.equ TWINT, 7
.equ TWEA, 6
.equ TWSTO, 4
.equ TWEN, 2
.equ BUFFER, 0x0100

    ldi r16, RAMEND & 0xff
    out SPL, r16
    ldi r16, RAMEND >> 8
    out SPH, r16
    ldi r16, 0x42 << 1
    sts TWAR, r16
    ldi r16, (1 << TWEA) | (1 << TWEN)
    sts TWCR, r16
    ldi r28, BUFFER & 0xff
    ldi r29, BUFFER >> 8
    ldi r30, BUFFER & 0xff
    ldi r31, BUFFER >> 8
wait:
    lds r16, TWCR
    sbrs r16, TWINT
    rjmp wait
    lds r16, TWSR
    andi r16, 0xf8
    cpi r16, 0x60
    breq addressed_write
    cpi r16, 0x80
    breq received
    cpi r16, 0xa8
    breq addressed_read
    cpi r16, 0xb8
    breq transmit
    cpi r16, 0x00
    breq bus_error
    rjmp ack

; SLA+W acknowledged: the bytes go to the start of the buffer.
addressed_write:
    ldi r28, BUFFER & 0xff
    ldi r29, BUFFER >> 8
    rjmp ack

; A data byte received and acknowledged: hold SCL about 25 µs (66 × 3 cycles at 8 MHz),
; then store it.
received:
    ldi r18, 66
hold:
    dec r18
    brne hold
    lds r17, TWDR
    st Y+, r17
    rjmp ack

; SLA+R acknowledged: the first byte of the buffer, plus 1.
addressed_read:
    ldi r30, BUFFER & 0xff
    ldi r31, BUFFER >> 8
; A byte sent and acknowledged: the next one, plus 1.
transmit:
    ld r17, Z+
    inc r17
    sts TWDR, r17
    rjmp ack

bus_error:
    ldi r16, (1 << TWINT) | (1 << TWEA) | (1 << TWSTO) | (1 << TWEN)
    sts TWCR, r16
    rjmp wait

ack:
    ldi r16, (1 << TWINT) | (1 << TWEA) | (1 << TWEN)
    sts TWCR, r16
    rjmp wait
