// Traffic lights. Press the button to cross: the cars stop, the walkers get green, and the buzzer
// beeps while they may cross. No library needed.

const byte BUTTON = 2;
const byte WALK = 5, WAIT = 6;                  // the walkers' lights
const byte BEEP = 8;
const byte GREEN = 10, YELLOW = 11, RED = 12;  // the cars' lights

volatile bool asked = false;

void ask() {
  asked = true;
}

void cars(byte lit) {
  digitalWrite(GREEN, lit == GREEN);
  digitalWrite(YELLOW, lit == YELLOW);
  digitalWrite(RED, lit == RED);
}

void walkers(bool walk) {
  digitalWrite(WALK, walk);
  digitalWrite(WAIT, !walk);
}

void setup() {
  Serial.begin(9600);
  pinMode(BUTTON, INPUT_PULLUP);
  const byte outputs[] = {WALK, WAIT, BEEP, GREEN, YELLOW, RED};
  for (byte pin : outputs) {
    pinMode(pin, OUTPUT);
  }
  attachInterrupt(digitalPinToInterrupt(BUTTON), ask, FALLING);
  cars(GREEN);
  walkers(false);
  Serial.println("Press the button to cross");
}

void loop() {
  if (!asked) {
    return;
  }
  Serial.println("Wait");
  delay(1000);
  cars(YELLOW);
  delay(1500);
  cars(RED);
  delay(1000);

  Serial.println("Cross");
  walkers(true);
  for (int k = 0; k < 8; k++) {
    tone(BEEP, 1000, 100);
    delay(500);
  }
  // Hurry: the green light blinks and the beeps are quicker.
  for (int k = 0; k < 8; k++) {
    digitalWrite(WALK, k % 2);
    tone(BEEP, 1500, 60);
    delay(250);
  }

  walkers(false);
  delay(1000);
  cars(GREEN);
  asked = false;
  Serial.println("Cars go");
}
