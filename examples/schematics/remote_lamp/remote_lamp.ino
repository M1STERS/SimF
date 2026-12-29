// A lamp of any colour and its remote control. OK switches it on and off, UP and DOWN make it
// brighter and darker, and 1 to 6 choose its colour. No library needed: the remote's code (NEC) is
// read from the times between the falls of the receiver's output.

const byte IR = 2;
const byte LEDS[3] = {9, 10, 11};  // red, green and blue

const byte COLORS[6][3] = {
  {255, 0, 0}, {0, 255, 0}, {0, 0, 255}, {255, 120, 0}, {200, 0, 255}, {255, 255, 255},
};
const char* const NAMES[6] = {"red", "green", "blue", "orange", "violet", "white"};
// What the keys 1 to 6 send.
const byte KEYS[6] = {0x16, 0x19, 0x0D, 0x0C, 0x18, 0x5E};
const byte UP = 0x46, DOWN = 0x15, OK = 0x40;

volatile unsigned long code = 0;
volatile bool pressed = false;

// The output falls when a burst begins: 13.5 ms after the last one it is a new word, 1.125 ms a 0
// and 2.25 ms a 1.
void fall() {
  static unsigned long last = 0;
  static byte bits = 32;
  unsigned long now = micros(), gap = now - last;
  last = now;
  if (gap > 12500 && gap < 14500) {
    bits = 0;
  } else if (bits < 32 && gap > 900 && gap < 2600) {
    code = code >> 1 | (gap > 1700 ? 0x80000000 : 0);
    pressed = ++bits == 32;
  } else {
    bits = 32;
  }
}

byte color = 3;
byte bright = 8;  // of 10
bool on = true;

void show() {
  for (byte k = 0; k < 3; k++) {
    analogWrite(LEDS[k], on ? COLORS[color][k] * bright / 10 : 0);
  }
  Serial.print(on ? "On, " : "Off, ");
  Serial.print(NAMES[color]);
  Serial.print(", ");
  Serial.print(bright * 10);
  Serial.println(" %");
}

void setup() {
  Serial.begin(9600);
  pinMode(IR, INPUT);
  attachInterrupt(digitalPinToInterrupt(IR), fall, FALLING);
  Serial.println("Press the keys of the remote");
  show();
}

void loop() {
  if (!pressed) {
    return;
  }
  noInterrupts();
  unsigned long word = code;
  pressed = false;
  interrupts();
  byte key = word >> 16, inverse = word >> 24;
  if (byte(~key) != inverse) {
    return;  // not read right
  }
  if (key == OK) {
    on = !on;
  } else if (key == UP) {
    bright = min(bright + 2, 10);
  } else if (key == DOWN) {
    bright = max(bright - 2, 2);
  }
  for (byte k = 0; k < 6; k++) {
    if (key == KEYS[k]) {
      color = k;
    }
  }
  show();
}
