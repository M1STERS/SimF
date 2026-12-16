// Phase 8's exit check: the potentiometer's wiper on A0 sets the LED's PWM on D9
// (0 to 1023 becomes 0 to 255), and each new ADC code is printed on its own line at
// 9600 Bd, so that the serial terminal shows what the chip read.
int last = -1;

void setup() {
  pinMode(9, OUTPUT);
  Serial.begin(9600);
}

void loop() {
  int a = analogRead(A0);
  analogWrite(9, a / 4);
  if (a != last) {
    Serial.println(a);
    last = a;
  }
}
