// A ring of 16 WS2812 lights. Turn the encoder to change the speed and the way it turns; press it
// for the next show. No library needed: `send` makes the lights' signal, cycle by cycle.

const byte CLK_PIN = 2, DT_PIN = 3, KNOB = 4;
const byte LIGHTS = 6;  // PD6
const byte COUNT = 16;

byte colors[3 * COUNT];  // green, red and blue of each light

// Each bit takes 20 cycles of 16 MHz, 1.25 microseconds: high for 5 of them is a 0, for 13 a 1.
void send(const byte* bytes, byte count) {
  byte high = PORTD | _BV(PD6), low = PORTD & ~_BV(PD6);
  noInterrupts();
  while (count--) {
    byte value = *bytes++, bits = 8;
    asm volatile(
      "1: out %[port], %[high] \n"
      "   rjmp .+0             \n"
      "   nop                  \n"
      "   sbrs %[value], 7     \n"
      "   out %[port], %[low]  \n"  // a 0 ends here
      "   lsl %[value]         \n"
      "   rjmp .+0             \n"
      "   rjmp .+0             \n"
      "   rjmp .+0             \n"
      "   out %[port], %[low]  \n"  // and a 1 here
      "   dec %[bits]          \n"
      "   rjmp .+0             \n"
      "   nop                  \n"
      "   brne 1b              \n"
      : [value] "+r"(value), [bits] "+r"(bits)
      : [port] "I"(_SFR_IO_ADDR(PORTD)), [high] "r"(high), [low] "r"(low));
  }
  interrupts();
}

void light(byte k, byte red, byte green, byte blue) {
  colors[3 * k] = green;
  colors[3 * k + 1] = red;
  colors[3 * k + 2] = blue;
}

// A colour of the rainbow: 0 to 255 goes round once.
void rainbow(byte k, byte hue, byte bright) {
  if (hue == 255) hue = 0;
  byte part = hue % 85 * 3;
  byte up = part * bright / 255, down = (255 - part) * bright / 255;
  switch (hue / 85) {
    case 0: light(k, down, up, 0); break;
    case 1: light(k, 0, down, up); break;
    default: light(k, up, 0, down);
  }
}

byte show = 0;
int speed = 3;
int place = 0;  // where the show is, in sixteenths of a light

void draw() {
  for (byte k = 0; k < COUNT; k++) {
    int behind = (place / 16 - k + 2 * COUNT) % COUNT;
    switch (show) {
      case 0: rainbow(k, k * 16 + place, 160); break;
      case 1: rainbow(k, place / 4, behind < 6 ? 200 >> behind : 0); break;
      case 2: behind % 8 < 4 ? light(k, 160, 0, 0) : light(k, 0, 0, 160); break;
    }
  }
  send(colors, sizeof colors);
}

void setup() {
  Serial.begin(9600);
  pinMode(CLK_PIN, INPUT_PULLUP);
  pinMode(DT_PIN, INPUT_PULLUP);
  pinMode(KNOB, INPUT_PULLUP);
  pinMode(LIGHTS, OUTPUT);
  Serial.println("Turn the encoder, or press it");
}

void loop() {
  static bool clock_was = true, knob_was = true;
  static unsigned long next = 0;

  bool clock = digitalRead(CLK_PIN);
  if (clock_was && !clock) {
    int wanted = constrain(speed + (digitalRead(DT_PIN) ? 1 : -1), -12, 12);
    if (wanted != speed) {
      speed = wanted;
      Serial.print("Speed ");
      Serial.println(speed);
    }
  }
  clock_was = clock;

  bool knob = digitalRead(KNOB);
  if (knob_was && !knob) {
    show = (show + 1) % 3;
    Serial.print("Show ");
    Serial.println(show + 1);
  }
  knob_was = knob;

  if (millis() >= next) {
    next = millis() + 40;  // 25 pictures a second
    place = (place + speed + 1024) % 1024;
    draw();
  }
  delay(1);
}
