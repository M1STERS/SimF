// "analog": analogRead() of A0 to A3 (AVCC as the reference), each printed
// on its own line at 9600 Bd, once.
void setup() {
  Serial.begin(9600);
  for (int channel = A0; channel <= A3; channel++) {
    Serial.println(analogRead(channel));
  }
}

void loop() {}
