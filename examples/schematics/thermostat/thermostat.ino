// A thermostat on an ESP32-C3. An LM35 measures the room (IO3), a relay switches the heater (IO10),
// an OLED display shows both (IO6 and IO7), and two buttons change the target (IO0 and IO1).
//
// The board also makes the Wi-Fi network "SimF thermostat" and serves a page at http://192.168.4.1
// that does the same from a phone, with the last two minutes as a chart. The target is kept in the
// flash: press RST on the board, and it is still there.
//
// No library to install: all of it comes with the ESP32's boards.
#include <Preferences.h>
#include <WebServer.h>
#include <WiFi.h>

#include "page.h"
#include "screen.h"
#include "script.h"
#include "style.h"

const int SENSOR = 3, HEATER = 10, COLDER = 0, WARMER = 1, SDA_PIN = 6, SCL_PIN = 7;
const float LOWEST = 5, HIGHEST = 35;
const float BAND = 0.3;  // the heater goes on this much below the target, and off this much above
const int HISTORY = 120;

WebServer server(80);
Preferences kept;
Screen screen;

float temperature = 0, target = 21;
bool heating = false;
int16_t history[HISTORY][3];  // tenths of a degree: the room, the target; and the heater
int measured = 0;
unsigned long changed = 0;  // when the target was changed and is not kept yet, or 0

void setTarget(float wanted) {
  if (isnan(wanted)) {
    return;
  }
  wanted = constrain(round(wanted * 2) / 2, LOWEST, HIGHEST);  // halves of a degree
  if (wanted != target) {
    target = wanted;
    changed = max(millis(), 1ul);
    Serial.printf("Target %.1f\n", target);
  }
}

void measure() {
  // 10 millivolts for each degree. An average, as a real converter's readings are noisy.
  uint32_t sum = 0;
  for (int k = 0; k < 16; k++) {
    sum += analogReadMilliVolts(SENSOR);
  }
  temperature = sum / 16.0 / 10;
}

void control() {
  bool wanted = heating ? temperature < target + BAND : temperature < target - BAND;
  if (wanted != heating) {
    heating = wanted;
    digitalWrite(HEATER, heating ? LOW : HIGH);  // the relay's board works with a low
    Serial.printf("%.1f degrees: heater %s\n", temperature, heating ? "on" : "off");
  }
}

void draw() {
  static float shown[3] = {-100};  // sent only when something on it changes
  float now[3] = {round(temperature * 10), target, float(heating)};
  if (memcmp(shown, now, sizeof now) == 0) {
    return;
  }
  memcpy(shown, now, sizeof now);
  char text[12];
  screen.clear();
  snprintf(text, sizeof text, "%.1f", temperature);
  int x = screen.text(4, 4, 6, text);
  screen.text(x, 4, 2, "C");
  snprintf(text, sizeof text, "SET %.1f", target);
  screen.text(4, 48, 3, text);
  if (heating) {
    screen.text(100, 48, 2, "ON");
    screen.box(100, 60, 14, 2);
  }
  screen.show();
}

void sendState() {
  char text[120];
  snprintf(text, sizeof text,
           "{\"temperature\":%.1f,\"target\":%.1f,\"heating\":%s,\"measured\":%d}", temperature,
           target, heating ? "true" : "false", measured);
  server.send(200, "application/json", text);
}

// The last measurements, one a second, the oldest first: [room, target, heater].
void sendHistory() {
  String s = "[";
  char text[32];
  for (int k = max(0, measured - HISTORY); k < measured; k++) {
    int16_t *at = history[k % HISTORY];
    snprintf(text, sizeof text, "%s[%.1f,%.1f,%d]", s.length() > 1 ? "," : "", at[0] / 10.0,
             at[1] / 10.0, at[2]);
    s += text;
  }
  server.send(200, "application/json", s + "]");
}

// POST /target?degrees=21.5
void changeTarget() {
  if (!server.hasArg("degrees")) {
    server.send(400, "text/plain", "degrees is missing");
    return;
  }
  setTarget(server.arg("degrees").toFloat());
  control();
  sendState();
}

void setup() {
  Serial.begin(115200);
  digitalWrite(HEATER, HIGH);  // off, before the pin is an output
  pinMode(HEATER, OUTPUT);
  pinMode(COLDER, INPUT_PULLUP);
  pinMode(WARMER, INPUT_PULLUP);
  analogSetAttenuation(ADC_0db);  // up to 0.81 V, 81 degrees: the finest it reads
  screen.begin(SDA_PIN, SCL_PIN);

  kept.begin("thermostat");
  target = kept.getFloat("target", target);
  Serial.printf("Target %.1f, from the flash\n", target);

  WiFi.softAP("SimF thermostat");
  server.on("/", HTTP_GET, [] { server.send(200, "text/html; charset=utf-8", PAGE); });
  server.on("/style.css", HTTP_GET, [] { server.send(200, "text/css", STYLE); });
  server.on("/script.js", HTTP_GET, [] { server.send(200, "text/javascript", SCRIPT); });
  server.on("/state", HTTP_GET, sendState);
  server.on("/history", HTTP_GET, sendHistory);
  server.on("/target", HTTP_POST, changeTarget);
  server.begin();
  Serial.print("The thermostat's page is at http://");
  Serial.println(WiFi.softAPIP());
}

void loop() {
  static unsigned long next = 0;
  static bool was[2] = {HIGH, HIGH};
  static unsigned long moved[2] = {0, 0};
  server.handleClient();

  const int buttons[2] = {COLDER, WARMER};
  for (int k = 0; k < 2; k++) {
    bool now = digitalRead(buttons[k]);
    if (now == was[k] || millis() - moved[k] < 30) {
      continue;  // a contact bounces for some milliseconds
    }
    was[k] = now;
    moved[k] = millis();
    if (now == LOW) {
      setTarget(target + (k ? 0.5 : -0.5));
      next = 0;  // shown at once
    }
  }

  static unsigned long recorded = 0;
  if (millis() >= next) {
    next = millis() + 250;
    measure();
    control();
    draw();
    if (measured == 0 || millis() - recorded >= 1000) {
      recorded = millis();
      int16_t *at = history[measured++ % HISTORY];
      at[0] = round(temperature * 10);
      at[1] = round(target * 10);
      at[2] = heating;
    }
  }

  // Written once it has stayed the same for a second: a flash wears with each writing.
  if (changed && millis() - changed >= 1000) {
    changed = 0;
    kept.putFloat("target", target);
    Serial.println("Target kept");
  }
  delay(5);
}
