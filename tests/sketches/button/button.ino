// "button": each falling edge on pin 2 (PD2, INT0) toggles the LED pin
// (13, PB5) in an interrupt handler. Timer0's overflow interrupt (millis()) is turned
// off: it would delay the handler by its own few microseconds now and then.
volatile bool on = false;

void toggle() {
  on = !on;
  digitalWrite(13, on);
}

void setup() {
  TIMSK0 = 0;
  pinMode(13, OUTPUT);
  pinMode(2, INPUT_PULLUP);
  attachInterrupt(digitalPinToInterrupt(2), toggle, FALLING);
}

void loop() {}
