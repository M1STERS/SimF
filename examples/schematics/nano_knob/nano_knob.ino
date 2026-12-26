// The knob on A7, which an Uno has not, sets the LED's PWM on D3, and Serial tells it.
void setup() {
  Serial.begin(9600);
  pinMode(3, OUTPUT);
}

void loop() {
  int knob = analogRead(A7);
  analogWrite(3, knob / 4);
  Serial.println(knob);
  delay(100);
}
