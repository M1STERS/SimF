// Each byte received on D0 sets the LED's PWM on D9.
void setup() {
  Serial.begin(38400);
  pinMode(9, OUTPUT);
}

void loop() {
  if (Serial.available()) {
    analogWrite(9, Serial.read());
  }
}
