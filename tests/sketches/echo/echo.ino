// "echo": sends back each byte it receives, at 9600 Bd.
void setup() {
  Serial.begin(9600);
}

void loop() {
  if (Serial.available()) {
    Serial.write(Serial.read());
  }
}
