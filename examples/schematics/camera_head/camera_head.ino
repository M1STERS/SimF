// A camera's head: two servos turn it (D25 and D26), a lamp lights what it sees (D23) and an
// ultrasonic sensor measures how far that is (D5 and D18). It obeys the remote control on another
// board (see camera_remote) and answers each order. With no order for half a second it stands still.
//
// No library to install: all of it comes with the ESP32's boards.
#include <WiFi.h>
#include <esp_now.h>

#include "messages.h"

const int PAN = 25, TILT = 26, LAMP = 23, TRIG = 5, ECHO_PIN = 18;

volatile Order order = {ORDER, 0, 0, false};
volatile unsigned long heardAt = 0;

void heard(const esp_now_recv_info_t *, const uint8_t *data, int length) {
  if (length == sizeof(Order) && data[0] == ORDER) {
    memcpy((void *)&order, data, sizeof(Order));
    heardAt = millis();
  }
}

// An SG90: a pulse of 0.5 to 2.4 ms, 50 times a second, is 0 to 180 degrees.
void point(int pin, float degrees) {
  ledcWrite(pin, (500 + degrees * 1900 / 180) * 16384 / 20000);
}

// How far the thing in front is, in centimetres: 400 if there is none.
int look() {
  digitalWrite(TRIG, HIGH);
  delayMicroseconds(10);
  digitalWrite(TRIG, LOW);
  unsigned long echo = pulseIn(ECHO_PIN, HIGH, 25000);  // microseconds, there and back
  return echo ? min((echo + 29) / 58, 400ul) : 400;
}

void setup() {
  Serial.begin(115200);
  ledcAttach(PAN, 50, 14);
  ledcAttach(TILT, 50, 14);
  point(PAN, 90);
  point(TILT, 90);
  pinMode(LAMP, OUTPUT);
  pinMode(TRIG, OUTPUT);
  pinMode(ECHO_PIN, INPUT);
  WiFi.mode(WIFI_STA);
  esp_now_peer_info_t peer = {};
  memcpy(peer.peer_addr, EVERYONE, 6);
  if (esp_now_init() != ESP_OK || esp_now_add_peer(&peer) != ESP_OK ||
      esp_now_register_recv_cb(heard) != ESP_OK) {
    Serial.println("ESP-NOW did not start");
    return;
  }
  Serial.println("ready: waiting for the remote");
}

void loop() {
  static float pan = 90, tilt = 90;
  static unsigned long before = millis(), answered = 0;
  static int distance = 400;
  unsigned long now = millis();
  float seconds = (now - before) / 1000.0;
  before = now;

  bool obeying = heardAt && now - heardAt < 500;
  if (obeying) {
    // The stick says how fast, not where: all the way is 90 degrees a second.
    pan = constrain(pan + order.x * 0.9f * seconds, 0.0f, 180.0f);
    tilt = constrain(tilt + order.y * 0.9f * seconds, 0.0f, 180.0f);
    point(PAN, pan);
    point(TILT, tilt);
  }
  digitalWrite(LAMP, obeying && order.lamp);

  static unsigned long nextLook = 0;
  if (now >= nextLook) {
    nextLook = now + 200;
    distance = look();
  }
  if (heardAt != answered) {
    answered = heardAt;
    Report report = {REPORT, int16_t(round(pan)), int16_t(round(tilt)), int16_t(distance)};
    esp_now_send(EVERYONE, (const uint8_t *)&report, sizeof report);
  }
  delay(10);
}
