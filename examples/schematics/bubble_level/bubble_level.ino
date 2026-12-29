// A spirit level: the "bubble" on the 8x8 matrix goes to the higher side. Click the MPU6050 while it
// plays and change its accel_x and accel_y (0.3 g is about 17 degrees). No extra library: Wire comes
// with the board.
#include <Wire.h>

const int DIN = 23, CLK = 18, CS = 5;
const byte MPU = 0x68;

void matrix(byte address, byte value) {
  digitalWrite(CS, LOW);
  shiftOut(DIN, CLK, MSBFIRST, address);
  shiftOut(DIN, CLK, MSBFIRST, value);
  digitalWrite(CS, HIGH);
}

void write_mpu(byte address, byte value) {
  Wire.beginTransmission(MPU);
  Wire.write(address);
  Wire.write(value);
  Wire.endTransmission();
}

void setup() {
  Serial.begin(115200);
  pinMode(DIN, OUTPUT);
  pinMode(CLK, OUTPUT);
  pinMode(CS, OUTPUT);
  digitalWrite(CS, HIGH);
  matrix(0x0F, 0);  // no test
  matrix(0x09, 0);  // rows as they come, not digits
  matrix(0x0B, 7);  // all eight rows
  matrix(0x0A, 8);  // half bright
  matrix(0x0C, 1);  // on
  Wire.begin(21, 22);
  write_mpu(0x6B, 0);  // wake up; it measures 2 g at the most
  Serial.println("Tilt the sensor");
}

void loop() {
  Wire.beginTransmission(MPU);
  Wire.write(0x3B);  // the acceleration, six bytes
  Wire.endTransmission(false);
  Wire.requestFrom(MPU, (byte)4);
  int16_t x = Wire.read() << 8;
  x |= Wire.read();
  int16_t y = Wire.read() << 8;
  y |= Wire.read();
  float gx = x / 16384.0, gy = y / 16384.0;

  // The bubble is 2 by 2 dots: from the middle, 0.15 g for each dot.
  int column = constrain(3 + round(gx / 0.15), 0, 6);
  int row = constrain(3 - round(gy / 0.15), 0, 6);
  for (int r = 0; r < 8; r++) {
    byte dots = r == row || r == row + 1 ? 0xC0 >> column : 0;
    if (r == 0 || r == 7) {
      dots |= 0x81;  // the corners
    }
    matrix(r + 1, dots);
  }

  static unsigned long next = 0;
  if (millis() >= next) {
    next += 500;
    Serial.printf("x %.2f g, y %.2f g%s\n", gx, gy, column == 3 && row == 3 ? ": level" : "");
  }
  delay(40);
}
