// "twi", the master: after 5 ms (the slave sets its address meanwhile),
// writes "simf" to the slave at address 8, then asks it for four bytes, and prints
// endTransmission()'s result, a space, and what it read, on Serial at 9600 Bd.
#include <Wire.h>

void setup() {
  Serial.begin(9600);
  Wire.begin();
  delay(5);
  Wire.beginTransmission(8);
  Wire.write("simf");
  byte result = Wire.endTransmission();
  Serial.print(result);
  Serial.print(' ');
  Wire.requestFrom(8, 4);
  while (Wire.available()) {
    Serial.write(Wire.read());
  }
}

void loop() {}
