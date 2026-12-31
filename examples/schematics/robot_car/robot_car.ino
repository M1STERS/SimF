// A small robot car that you drive from a phone, by Bluetooth Low Energy. Connect the phone to
// "SimF car" and write to its values:
//
//   Drive    forward, back, left, right or stop; with a speed if you like: "forward 60"
//   Lights   on or off
//   Horn     anything
//   Distance is told by the car: what the ultrasonic sensor sees in front, in centimetres
//
// Two motors on an L298N module (D14, D25 to D27, D32 and D33), the sensor on D5 and D18, the lights on D23 and a
// buzzer on D19. Going forward, it stops by itself and beeps when something is nearer than
// 20 cm, and it stops when the phone leaves.
//
// No library to install: all of it comes with the ESP32's boards.
#include <BLE2901.h>
#include <BLE2902.h>
#include <BLEDevice.h>

// The motors: a PWM for the speed and two pins for the way it turns, left then right.
const int SPEED[2] = {25, 32}, AHEAD[2] = {26, 14}, BACK[2] = {27, 33};
const int TRIG = 5, ECHO_PIN = 18, LIGHTS = 23, BUZZER = 19;
const int NEAR = 20;  // centimetres

// Numbers of our own, drawn at random: Bluetooth has none for a car.
#define SERVICE "5d0c0001-8a5e-4f0b-b9f4-6d1f0b7c2e91"
#define DRIVE_VALUE "5d0c0002-8a5e-4f0b-b9f4-6d1f0b7c2e91"
#define LIGHTS_VALUE "5d0c0003-8a5e-4f0b-b9f4-6d1f0b7c2e91"
#define HORN_VALUE "5d0c0004-8a5e-4f0b-b9f4-6d1f0b7c2e91"
#define DISTANCE_VALUE "5d0c0005-8a5e-4f0b-b9f4-6d1f0b7c2e91"

BLECharacteristic *drive, *lights, *horn, *distance;
volatile int going[2] = {0, 0};     // each motor's speed, -100 to 100
volatile unsigned long beepEnd = 0;  // when the horn is to stop

void motors(int left, int right) {
  const int speeds[2] = {left, right};
  for (int k = 0; k < 2; k++) {
    going[k] = speeds[k];
    digitalWrite(AHEAD[k], speeds[k] > 0);
    digitalWrite(BACK[k], speeds[k] < 0);
    ledcWrite(SPEED[k], abs(speeds[k]) * 255 / 100);
  }
}

void beep(int milliseconds) {
  ledcWriteTone(BUZZER, 1200);
  beepEnd = millis() + milliseconds;
}

// "forward 60": the word, and a speed that may be left out. False for any other word.
bool obey(String order) {
  order.trim();
  order.toLowerCase();
  int space = order.indexOf(' ');
  int speed = space < 0 ? 80 : constrain(order.substring(space + 1).toInt(), 0, 100);
  String word = space < 0 ? order : order.substring(0, space);
  if (word == "forward") motors(speed, speed);
  else if (word == "back") motors(-speed, -speed);
  else if (word == "left") motors(-speed, speed);
  else if (word == "right") motors(speed, -speed);
  else if (word == "stop") motors(0, 0);
  else return false;
  Serial.printf("%s: motors %d and %d\n", word.c_str(), going[0], going[1]);
  return true;
}

class Connections : public BLEServerCallbacks {
  void onConnect(BLEServer *) override { Serial.println("the phone is connected"); }
  void onDisconnect(BLEServer *) override {
    motors(0, 0);
    Serial.println("the phone has left: stopped");
    BLEDevice::startAdvertising();
  }
};

class Written : public BLECharacteristicCallbacks {
  void onWrite(BLECharacteristic *value) override {
    String text = value->getValue();
    if (value == drive) {
      if (!obey(text)) {
        value->setValue("write forward, back, left, right or stop");
      }
    } else if (value == lights) {
      bool on = text == "on";
      digitalWrite(LIGHTS, on);
      value->setValue(on ? "on" : "off");  // whatever else was written means off
      Serial.println(on ? "lights on" : "lights off");
    } else {
      beep(400);
      Serial.println("horn");
    }
  }
};

BLECharacteristic *add(BLEService *service, const char *uuid, uint32_t properties, const char *name) {
  BLECharacteristic *value = service->createCharacteristic(uuid, properties);
  BLE2901 *description = new BLE2901();
  description->setDescription(name);
  value->addDescriptor(description);
  return value;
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
  for (int k = 0; k < 2; k++) {
    pinMode(AHEAD[k], OUTPUT);
    pinMode(BACK[k], OUTPUT);
    ledcAttach(SPEED[k], 500, 8);
  }
  motors(0, 0);
  pinMode(TRIG, OUTPUT);
  pinMode(ECHO_PIN, INPUT);
  pinMode(LIGHTS, OUTPUT);
  ledcAttach(BUZZER, 1200, 8);
  ledcWrite(BUZZER, 0);

  const uint32_t READ = BLECharacteristic::PROPERTY_READ, WRITE = BLECharacteristic::PROPERTY_WRITE,
                 NOTIFY = BLECharacteristic::PROPERTY_NOTIFY;
  BLEDevice::init("SimF car");
  BLEServer *server = BLEDevice::createServer();
  server->setCallbacks(new Connections());
  // (20 places: each value takes two, and one for each thing that describes it.)
  BLEService *service = server->createService(BLEUUID(SERVICE), 20);
  drive = add(service, DRIVE_VALUE, READ | WRITE, "Drive");
  drive->setValue("stop");
  lights = add(service, LIGHTS_VALUE, READ | WRITE, "Lights");
  lights->setValue("off");
  horn = add(service, HORN_VALUE, WRITE, "Horn");
  distance = add(service, DISTANCE_VALUE, READ | NOTIFY, "Distance");
  distance->addDescriptor(new BLE2902());
  for (BLECharacteristic *value : {drive, lights, horn}) {
    value->setCallbacks(new Written());
  }
  service->start();
  BLEAdvertising *advertising = BLEDevice::getAdvertising();
  advertising->addServiceUUID(SERVICE);
  advertising->setScanResponse(true);
  BLEDevice::startAdvertising();
  Serial.println("look for \"SimF car\" with the phone");
}

void loop() {
  static int told = -1;
  int now = look();
  if (now != told) {
    told = now;
    distance->setValue(String(now) + " cm");
    distance->notify();
  }
  bool ahead = going[0] > 0 && going[1] > 0;
  if (ahead && now < NEAR) {
    motors(0, 0);
    drive->setValue("stop");
    beep(200);
    Serial.printf("a wall at %d cm: stopped\n", now);
  }
  if (beepEnd && millis() >= beepEnd) {
    beepEnd = 0;
    ledcWrite(BUZZER, 0);
  }
  delay(60);
}
