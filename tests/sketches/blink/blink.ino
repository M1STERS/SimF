// "blink": the Uno's LED pin (13, PB5) high for 50 ms, low for 50 ms,
// timed by delay(), which counts Timer0's overflows (millis()).
void setup() {
  pinMode(13, OUTPUT);
}

void loop() {
  digitalWrite(13, HIGH);
  delay(50);
  digitalWrite(13, LOW);
  delay(50);
}
