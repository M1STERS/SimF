// A 4x3 keypad and a 4-digit 7-segment display (common cathode): each digit pressed comes
// in from the right, `*` clears the display. No library needed.

const byte ROWS[4] = {2, 3, 4, 5};
const byte COLUMNS[3] = {6, 7, 8};
// Each digit's transistor, the left one first; then the segments a to g.
const byte DIGITS[4] = {9, 10, 11, 12};
const byte SEGMENTS[7] = {A0, A1, A2, A3, A4, A5, 13};

const char KEYS[4][4] = {"123", "456", "789", "*0#"};

// The segments of 0 to 9: bit 0 is a, bit 6 is g.
const byte SHAPES[10] = {0x3F, 0x06, 0x5B, 0x4F, 0x66, 0x6D, 0x7D, 0x07, 0x7F, 0x6F};

byte shown[4] = {0, 0, 0, 0};  // the segments lit in each digit
char last = 0;                 // the key that was down at the last look

void setup() {
  Serial.begin(9600);
  for (byte pin : ROWS) {
    pinMode(pin, INPUT);
  }
  for (byte pin : COLUMNS) {
    pinMode(pin, INPUT_PULLUP);
  }
  for (byte pin : DIGITS) {
    pinMode(pin, OUTPUT);
  }
  for (byte pin : SEGMENTS) {
    pinMode(pin, OUTPUT);
  }
}

// The key held down, or 0: one row at a time is low, and a key takes its column with it.
char readKey() {
  char key = 0;
  for (byte r = 0; r < 4; r++) {
    pinMode(ROWS[r], OUTPUT);
    digitalWrite(ROWS[r], LOW);
    delayMicroseconds(10);
    for (byte c = 0; c < 3; c++) {
      if (digitalRead(COLUMNS[c]) == LOW) {
        key = KEYS[r][c];
      }
    }
    pinMode(ROWS[r], INPUT);
  }
  return key;
}

void loop() {
  // Each digit in turn for 2 ms: 125 times a second, too fast to see.
  for (byte d = 0; d < 4; d++) {
    for (byte s = 0; s < 7; s++) {
      digitalWrite(SEGMENTS[s], bitRead(shown[d], s));
    }
    digitalWrite(DIGITS[d], HIGH);
    delay(2);
    digitalWrite(DIGITS[d], LOW);
  }

  char key = readKey();
  if (key != 0 && key != last) {
    Serial.println(key);
    if (key >= '0' && key <= '9') {
      for (byte d = 0; d < 3; d++) {
        shown[d] = shown[d + 1];
      }
      shown[3] = SHAPES[key - '0'];
    } else if (key == '*') {
      for (byte d = 0; d < 4; d++) {
        shown[d] = 0;
      }
    }
  }
  last = key;
}
