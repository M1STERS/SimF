// A joystick turns a stepper motor through an A4988 driver: the farther it is pushed to a side, the
// faster. Its button takes the motor back to where it started. No library needed.

const byte STICK = A0;
const byte BUTTON = 2;
const byte STEP = 5;
const byte DIR = 6;

const float FASTEST = 2400;  // eighths of a step per second: 1.5 turns
const float RAMP = 25;     // the most the speed changes in each 5 ms

long position = 0;   // in eighths of a step: 1600 are a turn
float speed = 0;
bool home = false;
unsigned long last_step = 0, last_look = 0, last_report = 0;

void setup() {
  Serial.begin(9600);
  pinMode(BUTTON, INPUT_PULLUP);
  pinMode(STEP, OUTPUT);
  pinMode(DIR, OUTPUT);
  Serial.println("Push the joystick to a side");
}

void look() {
  int push = analogRead(STICK) - 512;  // -512 to 511
  if (abs(push) < 25) {
    push = 0;
  } else {
    home = false;
  }
  if (digitalRead(BUTTON) == LOW) {
    home = true;
  }
  float wanted = FASTEST * push / 512;
  if (home) {
    wanted = constrain(-4.0 * position, -FASTEST, FASTEST);
  }
  speed += constrain(wanted - speed, -RAMP, RAMP);
}

void loop() {
  if (millis() - last_look >= 5) {
    last_look += 5;
    look();
  }
  unsigned long between = abs(speed) >= 4 ? 1e6 / abs(speed) : 0;  // microseconds
  unsigned long since = micros() - last_step;
  if (between > 0 && since >= between) {
    // From when the step was due, so that being a little late does not add up.
    last_step += since < 2 * between ? between : since;
    digitalWrite(DIR, speed > 0);
    digitalWrite(STEP, HIGH);
    digitalWrite(STEP, LOW);
    position += speed > 0 ? 1 : -1;
  }
  if (millis() - last_report >= 500) {
    last_report += 500;
    Serial.print("At ");
    Serial.print(position * 360.0 / 1600);
    Serial.println(" degrees");
  }
}
