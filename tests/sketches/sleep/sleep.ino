// "sleep": sleeps in Power-down, woken by the watchdog's interrupt every
// 16 ms. At each wake: toggles the LED pin (13, PB5), writes the count of wakes into
// the EEPROM, reads it back and prints it at 9600 Bd. After eight wakes, it turns the
// watchdog off, prints "done" and sleeps for good.
#include <EEPROM.h>
#include <avr/sleep.h>
#include <avr/wdt.h>

volatile byte wakes = 0;

ISR(WDT_vect) {
  wakes++;
}

void setup() {
  pinMode(13, OUTPUT);
  Serial.begin(9600);
  // The watchdog in interrupt mode, 16 ms (WDP = 0), by its timed sequence.
  cli();
  wdt_reset();
  WDTCSR = _BV(WDCE) | _BV(WDE);
  WDTCSR = _BV(WDIE);
  sei();
  set_sleep_mode(SLEEP_MODE_PWR_DOWN);
}

void loop() {
  sleep_mode();
  digitalWrite(13, !digitalRead(13));
  EEPROM.write(0, wakes);
  Serial.println(EEPROM.read(0));
  // Power-down stops USART0's clock: the line must be sent before the next sleep.
  Serial.flush();
  if (wakes == 8) {
    wdt_disable();
    Serial.println("done");
    Serial.flush();
    sleep_mode();
  }
}
