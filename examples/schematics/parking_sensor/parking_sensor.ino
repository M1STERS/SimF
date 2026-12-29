// A parking sensor: the nearer the wall, the quicker it beeps. Click the ultrasonic sensor while it
// plays and change its distance. The display shows centimetres. No library needed.

const byte TRIG = 3, ECHO_PIN = 4;
const byte CLK = 5, DIO = 6;  // the display's
const byte BEEP = 8;
const byte GREEN = 10, YELLOW = 11, RED = 12;

// ---- The display (TM1637): a pin low, or let go for its resistor to pull up ----

void line(byte pin, bool high) {
  pinMode(pin, high ? INPUT : OUTPUT);
  delayMicroseconds(5);
}

void start() {
  line(DIO, false);
  line(CLK, false);
}

void stop() {
  line(DIO, false);
  line(CLK, true);
  line(DIO, true);
}

void write(byte value) {
  for (byte k = 0; k < 8; k++) {
    line(DIO, value >> k & 1);
    line(CLK, true);
    line(CLK, false);
  }
  line(DIO, true);  // the display answers in the ninth clock
  line(CLK, true);
  line(CLK, false);
}

const byte DIGITS[10] = {0x3F, 0x06, 0x5B, 0x4F, 0x66, 0x6D, 0x7D, 0x07, 0x7F, 0x6F};

// Shows a number up to 9999, or four lines for -1.
void show(int number) {
  byte segments[4];
  for (int k = 3; k >= 0; k--) {
    segments[k] = number < 0 ? 0x40 : (number > 0 || k == 3) ? DIGITS[number % 10] : 0;
    if (number > 0) {
      number /= 10;
    }
  }
  start();
  write(0x40);  // data, one after the other
  stop();
  start();
  write(0xC0);  // from the first digit
  for (byte s : segments) {
    write(s);
  }
  stop();
  start();
  write(0x8F);  // on, at its brightest
  stop();
}

void setup() {
  Serial.begin(9600);
  const byte outputs[] = {TRIG, BEEP, GREEN, YELLOW, RED};
  for (byte pin : outputs) {
    pinMode(pin, OUTPUT);
  }
  digitalWrite(CLK, LOW);
  digitalWrite(DIO, LOW);
}

void loop() {
  digitalWrite(TRIG, HIGH);
  delayMicroseconds(10);
  digitalWrite(TRIG, LOW);
  unsigned long echo = pulseIn(ECHO_PIN, HIGH, 30000);  // microseconds, there and back
  int distance = echo ? (echo + 29) / 58 : -1;          // centimetres
  show(distance);
  Serial.print(distance);
  Serial.println(" cm");

  bool seen = distance >= 0;
  digitalWrite(RED, seen && distance < 20);
  digitalWrite(YELLOW, seen && distance >= 20 && distance < 60);
  digitalWrite(GREEN, !seen || distance >= 60);

  if (!seen || distance >= 100) {
    delay(300);  // nothing near
  } else if (distance < 10) {
    tone(BEEP, 1500);  // stop!
    delay(150);
    return;
  } else {
    tone(BEEP, 1500, 60);
    delay(100 + 6 * distance);
  }
  noTone(BEEP);
}
