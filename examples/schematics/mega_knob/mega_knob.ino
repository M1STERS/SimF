// The knob on A15 goes to the other board on Serial1 (D18), as a byte from 0 to 255, and
// the LED on D44, Timer5's PWM, shines the other way round. Serial tells both.
void setup() {
  Serial.begin(9600);
  Serial1.begin(38400);
  pinMode(44, OUTPUT);
}

void loop() {
  byte knob = analogRead(A15) / 4;
  Serial.print("knob ");
  Serial.println(knob);
  Serial1.write(knob);
  analogWrite(44, 255 - knob);
  delay(50);
}
