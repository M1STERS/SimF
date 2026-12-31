// An OLED display of 128 by 64 dots (SSD1306 at I2C address 0x3C). Draw with `box` and `text`, then
// `show` sends the picture. No library to install: Wire comes with the board.
#pragma once
#include <Wire.h>

// Letters of 3 by 5 dots, five rows of three bits each: `text` draws them as large as asked.
const uint16_t DIGITS[10] = {
  0x7B6F, 0x2C97, 0x73E7, 0x72CF, 0x5BC9, 0x79CF, 0x79EF, 0x7252, 0x7BEF, 0x7BCF};
const uint16_t LETTERS[26] = {
  0x2BED, 0x6BAE, 0x3923, 0x6B6E, 0x79A7, 0x79A4, 0x396B, 0x5BED, 0x7497, 0x126A,
  0x5BAD, 0x4927, 0x5FED, 0x6B6D, 0x2B6A, 0x6BA4, 0x2B73, 0x6BAD, 0x388E, 0x7492,
  0x5B6F, 0x5B6A, 0x5BFD, 0x5AAD, 0x5A92, 0x72A7};

class Screen {
  static const uint8_t ADDRESS = 0x3C;
  uint8_t dots[1024];  // a byte is eight dots, one under the other
  bool on = false;     // from the first picture on: before it the display holds anything

  void command(std::initializer_list<uint8_t> bytes) {
    Wire.beginTransmission(ADDRESS);
    Wire.write(0x00);
    for (uint8_t b : bytes) Wire.write(b);
    Wire.endTransmission();
  }

 public:
  void begin(int sda, int scl) {
    Wire.begin(sda, scl, 400000);
    // Its pump on, rows one after the other, and the picture the right way up.
    command({0xAE, 0x8D, 0x14, 0x20, 0x00, 0xA1, 0xC8});
    clear();
  }

  void clear() { memset(dots, 0, sizeof dots); }

  void box(int x, int y, int width, int height) {
    for (int j = max(y, 0); j < min(y + height, 64); j++) {
      for (int i = max(x, 0); i < min(x + width, 128); i++) {
        dots[i + j / 8 * 128] |= 1 << j % 8;
      }
    }
  }

  // `text` from x, y; a dot of its letters is `size` dots wide. Gives where it ends.
  int text(int x, int y, int size, const char *text) {
    for (; *text; text++) {
      char c = toupper(*text);
      if (c == '.') {
        box(x, y + 4 * size, size, size);
        x += 2 * size;
        continue;
      }
      uint16_t letter = isDigit(c)          ? DIGITS[c - '0']
                        : c >= 'A' && c <= 'Z' ? LETTERS[c - 'A']
                        : c == '-'             ? 0x01C0
                                               : 0;
      for (int k = 0; k < 15; k++) {
        if (letter >> (14 - k) & 1) {
          box(x + k % 3 * size, y + k / 3 * size, size, size);
        }
      }
      x += 4 * size;
    }
    return x;
  }

  void show() {
    command({0x21, 0, 127, 0x22, 0, 7});
    for (int k = 0; k < 1024; k += 64) {
      Wire.beginTransmission(ADDRESS);
      Wire.write(0x40);
      Wire.write(dots + k, 64);
      Wire.endTransmission();
    }
    if (!on) {
      on = true;
      command({0xAF});
    }
  }
};
