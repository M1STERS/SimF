// The knob on D34 sets the LED's brightness on D26, and Serial tells it. The board's blue
// LED (D2) blinks, and holding BOOT (GPIO0) keeps it lit.
void setup() {
  Serial.begin(115200);
  pinMode(2, OUTPUT);
  pinMode(0, INPUT_PULLUP);
}

void loop() {
  static bool on = false;
  int knob = analogRead(34);
  analogWrite(26, knob / 16);
  on = !on;
  digitalWrite(2, on || digitalRead(0) == LOW);
  Serial.printf("knob %d = %lu mV\n", knob, (unsigned long)analogReadMilliVolts(34));
  delay(100);
}
