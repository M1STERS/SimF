; OK at 115200: waits about 4.8 ms (for the other chip to start listening), then sends
; "ok\n" from USART0 at 115200 baud, 8N1, then reads (and drops) every byte that comes
; back (they show in the USART's "received" events: unread, a third would be lost to
; a data overrun). At 16 MHz with U2X0, UBRR0 = 16: 117 647 baud, 2.1 % fast.
;
; Assembled with avr-gcc's binutils into ok115200.hex, for the netlist tests.
.include "m328p.inc"
; USART0's registers, data addresses (DS40002061B, Register Summary), and bits.
.equ UCSR0A, 0xc0
.equ UCSR0B, 0xc1
.equ UBRR0L, 0xc4
.equ UBRR0H, 0xc5
.equ UDR0, 0xc6
.equ U2X0, 1
.equ UDRE0, 5
.equ TXEN0, 3
.equ RXEN0, 4
.equ RXC0, 7

    ldi r16, RAMEND & 0xff
    out SPL, r16
    ldi r16, RAMEND >> 8
    out SPH, r16
    ; 100 × 256 × 3 cycles: 4.8 ms.
    ldi r18, 100
wait:
    ldi r19, 0
spin:
    dec r19
    brne spin
    dec r18
    brne wait
    ldi r16, 0
    sts UBRR0H, r16
    ldi r16, 16
    sts UBRR0L, r16
    ldi r16, 1 << U2X0
    sts UCSR0A, r16
    ldi r16, (1 << RXEN0) | (1 << TXEN0)
    sts UCSR0B, r16
    ldi r17, 'o'
    rcall send
    ldi r17, 'k'
    rcall send
    ldi r17, 10
    rcall send
done:
    lds r16, UCSR0A
    sbrs r16, RXC0
    rjmp done
    lds r16, UDR0
    rjmp done

; Sends r17 once the transmit buffer is free.
send:
    lds r16, UCSR0A
    sbrs r16, UDRE0
    rjmp send
    sts UDR0, r17
    ret
