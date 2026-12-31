// What the two boards tell each other. Both sketches have this same file.
#pragma once
#include <stdint.h>

const uint8_t EVERYONE[6] = {0xff, 0xff, 0xff, 0xff, 0xff, 0xff};
const uint8_t ORDER = 1, REPORT = 2;

// The remote to the camera, 20 times a second: the stick, -100 to 100 each way, and the lamp.
struct Order {
  uint8_t kind;
  int8_t x, y;
  bool lamp;
};

// The camera's answer to each: where it points, in degrees, and centimetres to what it sees.
struct Report {
  uint8_t kind;
  int16_t pan, tilt, distance;
};
