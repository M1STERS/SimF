// The potentiometer's wiper on A0 sets the LED's PWM on D9: 0 to 1023 becomes 0 to 255.
void setup() {
  pinMode(9, OUTPUT);
}

void loop() {
  analogWrite(9, analogRead(A0) / 4);
}
