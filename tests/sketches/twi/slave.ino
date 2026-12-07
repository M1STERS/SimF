// "twi", the slave at address 8: keeps the bytes it is sent, in capitals,
// and sends them back when asked.
#include <Wire.h>

char kept[8];
byte count = 0;

void received(int n) {
  count = 0;
  while (Wire.available()) {
    char c = Wire.read();
    if (count < sizeof kept) {
      kept[count++] = toupper(c);
    }
  }
}

void asked() {
  Wire.write((const uint8_t *)kept, count);
}

void setup() {
  Wire.begin(8);
  Wire.onReceive(received);
  Wire.onRequest(asked);
}

void loop() {}
