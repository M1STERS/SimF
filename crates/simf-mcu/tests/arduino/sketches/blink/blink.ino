// SimF's test sketch: blinks the Uno's LED (pin 13, PB5) with a cycle-counted delay,
// which needs no timer. `cargo xtask regen-arduino` compiles it to record
// arduino-cli's output (compile-ok.json).
void setup() {
  pinMode(13, OUTPUT);
}

void loop() {
  digitalWrite(13, HIGH);
  delayMicroseconds(500);
  digitalWrite(13, LOW);
  delayMicroseconds(500);
}
