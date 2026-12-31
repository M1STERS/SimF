// The remote control of a camera on another board (see camera_head). The joystick turns the camera
// (D34 and D35) and its button works the camera's lamp (D27). The display (D21 and D22) shows what
// the camera tells back: where it points, and how far the thing in front of it is.
//
// The two boards talk by ESP-NOW: no router, no network, about a millisecond on the way.
// No library to install: all of it comes with the ESP32's boards.
#include <WiFi.h>
#include <esp_now.h>

#include "messages.h"
#include "screen.h"

const int STICK_X = 34, STICK_Y = 35, BUTTON = 27, LINK = 26;

Screen screen;
Order order = {ORDER, 0, 0, false};
Report report = {};
volatile unsigned long heardAt = 0;  // when the camera last answered

void heard(const esp_now_recv_info_t *, const uint8_t *data, int length) {
  if (length == sizeof(Report) && data[0] == REPORT) {
    memcpy(&report, data, sizeof report);
    heardAt = millis();
  }
}

// -100 to 100, and 0 round the middle, where no stick rests exactly.
int stick(int pin) {
  int percent = (int(analogReadMilliVolts(pin)) - 1650) * 100 / 1500;
  return abs(percent) < 8 ? 0 : constrain(percent, -100, 100);
}

void draw(bool linked) {
  static char before[3][16];
  char rows[3][16];
  if (linked) {
    snprintf(rows[0], 16, "PAN %d", report.pan);
    snprintf(rows[1], 16, "TILT %d", report.tilt);
    snprintf(rows[2], 16, report.distance < 400 ? "SEES %d CM" : "SEES NOTHING", report.distance);
  } else {
    strcpy(rows[0], "NO CAMERA");
    rows[1][0] = rows[2][0] = 0;
  }
  bool same = true;
  for (int k = 0; k < 3; k++) {
    same = same && strcmp(rows[k], before[k]) == 0;
    strcpy(before[k], rows[k]);
  }
  if (same) {
    return;  // sent only when something on it changes
  }
  screen.clear();
  screen.text(0, 0, 3, rows[0]);
  screen.text(0, 22, 3, rows[1]);
  screen.text(0, 46, 2, rows[2]);
  screen.show();
}

void setup() {
  Serial.begin(115200);
  pinMode(BUTTON, INPUT_PULLUP);
  pinMode(LINK, OUTPUT);
  screen.begin(21, 22);
  WiFi.mode(WIFI_STA);
  esp_now_peer_info_t peer = {};
  memcpy(peer.peer_addr, EVERYONE, 6);
  if (esp_now_init() != ESP_OK || esp_now_add_peer(&peer) != ESP_OK ||
      esp_now_register_recv_cb(heard) != ESP_OK) {
    Serial.println("ESP-NOW did not start");
    return;
  }
  Serial.println("ready: move the stick");
}

void loop() {
  static bool was = HIGH, wasLinked = false;
  bool now = digitalRead(BUTTON);
  if (was == HIGH && now == LOW) {
    order.lamp = !order.lamp;
    Serial.println(order.lamp ? "lamp on" : "lamp off");
  }
  was = now;
  order.x = stick(STICK_X);
  order.y = stick(STICK_Y);
  esp_now_send(EVERYONE, (const uint8_t *)&order, sizeof order);

  bool linked = heardAt && millis() - heardAt < 500;
  digitalWrite(LINK, linked);
  if (linked != wasLinked) {
    wasLinked = linked;
    Serial.println(linked ? "the camera answers" : "the camera is silent");
  }
  draw(linked);
  delay(50);  // 20 orders a second
}
