// A room that you control from a web page. The board makes the Wi-Fi network "SimF room" and serves
// a small site at http://192.168.4.1: a page, its stylesheet and its script (see the other files).
//
// The room has a sensor for temperature and humidity (D4), one for light (D34), a ring of 16 lights
// (D27), a window blind moved by a servo (D13) and a wall switch (D32). With "Automatic" on, the
// ring goes on when it gets dark and the blind closes when it gets hot.
//
// On a real board, give the ring a 5 V supply of its own, with the grounds joined: all its lights at
// full white take almost 1 A, more than a USB port gives.
//
// No library to install: all of it comes with the ESP32's boards.
#include <WebServer.h>
#include <WiFi.h>

#include "page.h"
#include "script.h"
#include "style.h"

const int SENSOR = 4, LIGHT = 34, RING = 27, BLIND = 13, SWITCH = 32;
const int LIGHTS = 16;
const float DARK = 20, BRIGHT = 60;    // lux: the ring goes on below, and off above
const float HOT = 28, COOL = 26;       // degrees: the blind closes above, and opens below
const int HISTORY = 60;                // measurements kept for the page's charts
const unsigned long EVERY = 2000;      // milliseconds between two of them

WebServer server(80);

// ---- What the room is like ----

float temperature = NAN, humidity = NAN, lux = 0;
bool lamp = false, automatic = false;
uint32_t color = 0xffa040;  // red, green and blue
int level = 60;             // percent
int blind = 100;            // percent open
float history[HISTORY][2];  // temperature and light
int measured = 0;

// ---- The ring: 24 bits for each light, green first, each a high and a low ----

void showRing() {
  static rmt_data_t signal[LIGHTS * 24];
  int red = (color >> 16) * level / 100, green = (color >> 8 & 255) * level / 100,
      blue = (color & 255) * level / 100;
  uint32_t bits = lamp ? green << 16 | red << 8 | blue : 0;
  for (int k = 0; k < LIGHTS * 24; k++) {
    bool one = bits >> (23 - k % 24) & 1;
    // In tenths of a microsecond: 0.8 high and 0.4 low is a 1, the other way round a 0.
    signal[k].level0 = 1;
    signal[k].duration0 = one ? 8 : 4;
    signal[k].level1 = 0;
    signal[k].duration1 = one ? 4 : 8;
  }
  rmtWrite(RING, signal, LIGHTS * 24, RMT_WAIT_FOR_EVER);
}

// ---- The blind: a pulse of 0.5 to 2.4 ms, 50 times a second, is 0 to 180 degrees ----

void moveBlind() {
  int pulse = map(blind, 0, 100, 500, 2400);
  ledcWrite(BLIND, pulse * 16384L / 20000);
}

// ---- The sensors ----

// Reads the DHT22: five bytes, humidity and temperature in tenths, and their sum.
bool readSensor() {
  uint8_t bytes[5] = {0};
  digitalWrite(SENSOR, LOW);
  pinMode(SENSOR, OUTPUT);  // the start signal: low for a millisecond
  delayMicroseconds(1100);
  pinMode(SENSOR, INPUT_PULLUP);
  if (pulseIn(SENSOR, HIGH, 1000) == 0) {  // the answer: high for 80 microseconds
    return false;
  }
  for (int k = 0; k < 40; k++) {
    unsigned long high = pulseIn(SENSOR, HIGH, 1000);
    bytes[k / 8] = bytes[k / 8] << 1 | (high > 48);  // 26 is a 0 and 70 a 1
  }
  if (uint8_t(bytes[0] + bytes[1] + bytes[2] + bytes[3]) != bytes[4]) {
    return false;
  }
  humidity = (bytes[0] << 8 | bytes[1]) / 10.0;
  temperature = ((bytes[2] & 0x7F) << 8 | bytes[3]) / 10.0;
  if (bytes[2] & 0x80) {
    temperature = -temperature;
  }
  return true;
}

// The photoresistor is above a resistor of 10 kilohms: 14 kilohms at 10 lux, less in more light.
float readLight() {
  float volts = analogReadMilliVolts(LIGHT) / 1000.0;
  if (volts < 0.15) {
    return 0;  // darker than the converter can tell
  }
  float ohms = 10000 * (3.3 - volts) / volts;
  return 10 * pow(14000 / max(ohms, 1.0f), 1 / 0.6);
}

void measure() {
  if (!readSensor()) {
    Serial.println("The sensor did not answer");
  }
  lux = readLight();
  history[measured % HISTORY][0] = temperature;
  history[measured % HISTORY][1] = lux;
  measured++;
  if (automatic) {
    bool wanted = lamp ? lux < BRIGHT : lux < DARK;
    if (wanted != lamp) {
      lamp = wanted;
      showRing();
      Serial.println(lamp ? "It is dark: lights on" : "It is bright: lights off");
    }
    int open = temperature > HOT ? 0 : temperature < COOL ? 100 : blind;
    if (open != blind) {
      blind = open;
      moveBlind();
      Serial.println(blind ? "It is cool: blind open" : "It is hot: blind closed");
    }
  }
}

// ---- What the page asks for ----

// A number for JSON, which has no NaN.
String number(float value) {
  return isnan(value) ? String("null") : String(value, 1);
}

void sendState() {
  String s = "{\"temperature\":" + number(temperature) + ",\"humidity\":" + number(humidity) +
             ",\"lux\":" + number(lux) + ",\"lamp\":" + (lamp ? "true" : "false") +
             ",\"level\":" + level + ",\"blind\":" + blind +
             ",\"automatic\":" + (automatic ? "true" : "false");
  char text[8];
  snprintf(text, sizeof text, "%06lx", (unsigned long)color);
  server.send(200, "application/json", s + ",\"color\":\"#" + text + "\",\"measured\":" + measured + "}");
}

// The last measurements, the oldest first.
void sendHistory() {
  String s = "{\"every\":" + String(EVERY / 1000) + ",\"values\":[";
  for (int k = max(0, measured - HISTORY); k < measured; k++) {
    float *at = history[k % HISTORY];
    s += "[" + number(at[0]) + "," + number(at[1]) + (k + 1 < measured ? "]," : "]");
  }
  server.send(200, "application/json", s + "]}");
}

// POST /set?lamp=1&color=ffa040&level=60&blind=30&automatic=0: any of them.
void change() {
  if (server.hasArg("lamp")) lamp = server.arg("lamp") == "1";
  if (server.hasArg("color")) color = strtoul(server.arg("color").c_str(), nullptr, 16) & 0xffffff;
  if (server.hasArg("level")) level = constrain(server.arg("level").toInt(), 0, 100);
  if (server.hasArg("blind")) blind = constrain(server.arg("blind").toInt(), 0, 100);
  if (server.hasArg("automatic")) automatic = server.arg("automatic") == "1";
  if (server.hasArg("lamp") || server.hasArg("color") || server.hasArg("level")) showRing();
  if (server.hasArg("blind")) moveBlind();
  sendState();
}

void setup() {
  Serial.begin(115200);
  pinMode(SENSOR, INPUT_PULLUP);
  pinMode(SWITCH, INPUT_PULLUP);
  rmtInit(RING, RMT_TX_MODE, RMT_MEM_NUM_BLOCKS_1, 10000000);  // tenths of a microsecond
  ledcAttach(BLIND, 50, 14);
  showRing();
  moveBlind();

  WiFi.softAP("SimF room");
  server.on("/", HTTP_GET, [] { server.send(200, "text/html; charset=utf-8", PAGE); });
  server.on("/style.css", HTTP_GET, [] { server.send(200, "text/css", STYLE); });
  server.on("/script.js", HTTP_GET, [] { server.send(200, "text/javascript", SCRIPT); });
  server.on("/state", HTTP_GET, sendState);
  server.on("/history", HTTP_GET, sendHistory);
  server.on("/set", HTTP_POST, change);
  server.begin();
  Serial.print("The room's page is at http://");
  Serial.println(WiFi.softAPIP());
}

void loop() {
  static unsigned long next = 0;
  static bool was = HIGH;
  static unsigned long moved = 0;
  server.handleClient();
  if (millis() >= next) {
    next = millis() + EVERY;
    measure();
  }
  bool now = digitalRead(SWITCH);
  if (now != was && millis() - moved >= 30) {  // a contact bounces for some milliseconds
    was = now;
    moved = millis();
    if (now == LOW) {
      lamp = !lamp;
      showRing();
      Serial.println(lamp ? "Switch: lights on" : "Switch: lights off");
    }
  }
  delay(5);
}
