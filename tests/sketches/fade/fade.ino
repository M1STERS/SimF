// "fade": analogWrite() at fixed duties on pin 6 (PD6, Timer0's OC0A, fast
// PWM) and pin 9 (PB1, Timer1's OC1A, phase correct PWM), while pin 5 (PD5, OC0B) fades
// up, step by step.
void setup() {
  analogWrite(6, 64);
  analogWrite(9, 191);
}

void loop() {
  for (int level = 0; level < 256; level += 5) {
    analogWrite(5, level);
    delay(2);
  }
}
