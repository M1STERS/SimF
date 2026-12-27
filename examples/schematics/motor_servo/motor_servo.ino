// A potentiometer sets a motor's speed and way, through an L298N module, and points an SG90.
// In the middle the motor stands; to one side it turns forward, to the other back.
// No library needed: Timer 1 makes the servo's pulses on pin 9.

const byte KNOB = A0;
const byte ENA = 5;  // a PWM: the speed
const byte IN1 = 7;
const byte IN2 = 8;
const byte SERVO = 9;

unsigned long next = 0;

void setup() {
  Serial.begin(9600);
  pinMode(IN1, OUTPUT);
  pinMode(IN2, OUTPUT);
  pinMode(SERVO, OUTPUT);
  // Timer 1 counts half microseconds up to 20 ms; pin 9 is high for the first OCR1A of them.
  TCCR1A = _BV(COM1A1) | _BV(WGM11);
  TCCR1B = _BV(WGM13) | _BV(WGM12) | _BV(CS11);
  ICR1 = 39999;
  OCR1A = 2 * 1450;
}

void loop() {
  int knob = analogRead(KNOB);  // 0 to 1023

  // The SG90: 500 to 2400 microseconds are 0 to 180 degrees.
  OCR1A = 2 * map(knob, 0, 1023, 500, 2400);

  // The motor: the farther from the middle, the faster.
  int speed = knob - 512;  // -512 to 511
  int duty = min(abs(speed) / 2, 255);
  if (duty < 20) {
    duty = 0;
  }
  digitalWrite(IN1, speed > 0);
  digitalWrite(IN2, speed < 0);
  analogWrite(ENA, duty);

  if (millis() >= next) {
    next += 500;
    Serial.print("Servo ");
    Serial.print(map(knob, 0, 1023, 0, 180));
    Serial.print(" degrees, motor duty ");
    Serial.println(speed < 0 ? -duty : duty);
  }
  delay(10);
}
