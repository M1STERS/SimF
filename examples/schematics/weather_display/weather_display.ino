// A DHT22's temperature and humidity on a 16x2 display. Click the sensor while it plays and move
// its two knobs. No library needed: the sensor and the display are read and written by hand.

const byte DATA = 2;
const byte RS = 7, E = 8;
const byte D4 = 9;  // D4 to D7 of the display are on pins 9 to 12

// ---- The display (HD44780), four bits at a time ----

void nibble(byte bits) {
  for (byte k = 0; k < 4; k++) {
    digitalWrite(D4 + k, bits >> k & 1);
  }
  digitalWrite(E, HIGH);
  delayMicroseconds(2);
  digitalWrite(E, LOW);
  delayMicroseconds(50);
}

void send(byte value, bool text) {
  digitalWrite(RS, text);
  nibble(value >> 4);
  nibble(value & 15);
}

void print_at(byte row, const char* text) {
  send(0x80 | (row ? 0x40 : 0), false);
  while (*text) {
    send(*text++, true);
  }
}

void start_display() {
  for (byte pin = RS; pin <= D4 + 3; pin++) {
    pinMode(pin, OUTPUT);
  }
  delay(50);
  digitalWrite(RS, LOW);
  nibble(3);
  delay(5);
  nibble(3);
  nibble(3);
  nibble(2);           // from here on, four bits
  send(0x28, false);   // two rows
  send(0x0C, false);   // on, with no cursor
  send(0x06, false);   // from left to right
  send(0x01, false);   // clear
  delay(2);
}

// ---- The sensor (DHT22) ----

// Reads five bytes: humidity and temperature in tenths, and their sum. False if they are wrong.
bool read_sensor(int& humidity, int& temperature) {
  byte bytes[5] = {0};
  digitalWrite(DATA, LOW);
  pinMode(DATA, OUTPUT);  // the start signal: low for a millisecond
  delayMicroseconds(1100);
  pinMode(DATA, INPUT_PULLUP);
  if (pulseIn(DATA, HIGH, 1000) == 0) {  // the answer: high for 80 microseconds
    return false;
  }
  for (byte k = 0; k < 40; k++) {
    unsigned long high = pulseIn(DATA, HIGH, 1000);
    bytes[k / 8] = bytes[k / 8] << 1 | (high > 48);  // 26 is a 0 and 70 a 1
  }
  if (byte(bytes[0] + bytes[1] + bytes[2] + bytes[3]) != bytes[4]) {
    return false;
  }
  humidity = bytes[0] << 8 | bytes[1];
  temperature = (bytes[2] & 0x7F) << 8 | bytes[3];
  if (bytes[2] & 0x80) {
    temperature = -temperature;
  }
  return true;
}

void setup() {
  Serial.begin(9600);
  pinMode(DATA, INPUT_PULLUP);
  start_display();
  print_at(0, "Weather display");
  delay(1500);  // the sensor wants a moment after power
}

void loop() {
  int humidity, temperature;
  char row[17];
  if (read_sensor(humidity, temperature)) {
    char number[8];
    dtostrf(temperature / 10.0, 6, 1, number);
    snprintf(row, sizeof row, "Temp  %s \xDF" "C ", number);
    print_at(0, row);
    dtostrf(humidity / 10.0, 6, 1, number);
    snprintf(row, sizeof row, "Humid %s %%  ", number);
    print_at(1, row);
    Serial.print(temperature / 10.0, 1);
    Serial.print(" C, ");
    Serial.print(humidity / 10.0, 1);
    Serial.println(" %");
  } else {
    print_at(1, "No answer       ");
    Serial.println("The sensor does not answer");
  }
  delay(2000);  // it measures every two seconds
}
