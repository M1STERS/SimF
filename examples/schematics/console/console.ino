// A console by Bluetooth: connect the phone to "SimF console" and write commands, as in a terminal.
// "help" lists them. An RGB LED (D25, D26 and D27), a buzzer (D32) and a knob (D34) obey.
//
// It uses Bluetooth Classic's serial line, which the ESP32 has and the ESP32-C3 has not. To add a
// command of your own, write its function and give it a line in COMMANDS.
//
// No library to install: all of it comes with the ESP32's boards.
#include <BluetoothSerial.h>

const int RED = 25, GREEN = 26, BLUE = 27, BUZZER = 32, KNOB = 34;

BluetoothSerial phone;
uint8_t color[3] = {0, 0, 0};
int blinks = 0;                 // half blinks left
unsigned long nextBlink = 0;
unsigned long ringsAt = 0;     // when the timer rings, or 0
unsigned long beepEnd = 0;
bool watching = false;

void light(bool on) {
  const int pins[3] = {RED, GREEN, BLUE};
  for (int k = 0; k < 3; k++) {
    ledcWrite(pins[k], on ? color[k] : 0);
  }
}

void beep(int hertz, int milliseconds) {
  ledcWriteTone(BUZZER, hertz);
  beepEnd = millis() + milliseconds;
}

// ---- The commands: each gets what is written after its name ----

struct Color {
  const char *name;
  uint8_t red, green, blue;
};
const Color COLORS[] = {
  {"red", 255, 0, 0},     {"green", 0, 255, 0},     {"blue", 0, 0, 255},  {"yellow", 255, 120, 0},
  {"purple", 160, 0, 255}, {"white", 255, 255, 255}, {"off", 0, 0, 0},
};

void led(String name) {
  for (const Color &c : COLORS) {
    if (name == c.name) {
      color[0] = c.red;
      color[1] = c.green;
      color[2] = c.blue;
      blinks = 0;
      light(true);
      phone.println("the LED is " + name);
      return;
    }
  }
  phone.print("led needs one of:");
  for (const Color &c : COLORS) {
    phone.print(String(" ") + c.name);
  }
  phone.println();
}

void blink(String times) {
  if (!color[0] && !color[1] && !color[2]) {
    phone.println("give the LED a colour first: led red");
    return;
  }
  blinks = 2 * constrain(times.toInt(), 1, 20);
  nextBlink = millis();
  phone.printf("%d blinks\n", blinks / 2);
}

void tune(String hertz) {
  int f = hertz.isEmpty() ? 1000 : constrain(hertz.toInt(), 100, 5000);
  beep(f, 300);
  phone.printf("%d Hz\n", f);
}

void timer(String seconds) {
  int s = seconds.toInt();
  if (s <= 0) {
    ringsAt = 0;
    phone.println("no timer: timer 10 rings in 10 seconds");
    return;
  }
  ringsAt = millis() + 1000ul * s;
  phone.printf("%d seconds from now\n", s);
}

void knob(String) {
  phone.printf("the knob is at %lu mV\n", (unsigned long)analogReadMilliVolts(KNOB));
}

void watch(String what) {
  watching = what != "off";
  phone.println(watching ? "each change of the knob is told: watch off ends it" : "the knob is left alone");
}

void status(String) {
  phone.printf("up %lu s, %lu bytes of memory free, timer %s\n", millis() / 1000,
               (unsigned long)ESP.getFreeHeap(), ringsAt ? "running" : "off");
}

void help(String);

struct Command {
  const char *name, *what;
  void (*run)(String);
};
const Command COMMANDS[] = {
  {"help", "this list", help},
  {"led", "a colour, or off: led blue", led},
  {"blink", "how many times: blink 3", blink},
  {"beep", "a tone in hertz: beep 440", tune},
  {"timer", "rings after some seconds: timer 10", timer},
  {"knob", "its voltage", knob},
  {"watch", "tells the knob's changes: watch, watch off", watch},
  {"status", "how the board is", status},
};

void help(String) {
  for (const Command &c : COMMANDS) {
    phone.printf("%-7s %s\n", c.name, c.what);
  }
}

void obey(String line) {
  line.trim();
  line.toLowerCase();
  if (line.isEmpty()) {
    return;
  }
  Serial.println("> " + line);
  int space = line.indexOf(' ');
  String name = space < 0 ? line : line.substring(0, space);
  String rest = space < 0 ? String() : line.substring(space + 1);
  rest.trim();
  for (const Command &c : COMMANDS) {
    if (name == c.name) {
      c.run(rest);
      return;
    }
  }
  phone.println(name + " is no command: write help");
}

void setup() {
  Serial.begin(115200);
  for (int pin : {RED, GREEN, BLUE}) {
    ledcAttach(pin, 1000, 8);
  }
  // 10 bits, not the 8 of the LED: pins set alike share a timer, and a tone would dim the LED.
  ledcAttach(BUZZER, 1000, 10);
  ledcWrite(BUZZER, 0);
  phone.setTimeout(100);
  phone.begin("SimF console");
  Serial.println("connect the phone to \"SimF console\"");
}

void loop() {
  if (phone.available()) {
    obey(phone.readStringUntil('\n'));
  }
  unsigned long now = millis();
  if (blinks && now >= nextBlink) {
    blinks--;
    nextBlink = now + 250;
    light(blinks % 2 == 0);  // dark first, lit at the end
  }
  if (ringsAt && now >= ringsAt) {
    ringsAt = 0;
    beep(2000, 600);
    phone.println("the time is up");
    Serial.println("the time is up");
  }
  if (beepEnd && now >= beepEnd) {
    beepEnd = 0;
    ledcWrite(BUZZER, 0);
  }
  static int told = 0;
  static unsigned long nextLook = 0;
  if (watching && now >= nextLook) {
    nextLook = now + 200;
    int mv = analogReadMilliVolts(KNOB);
    if (abs(mv - told) > 30) {
      told = mv;
      knob("");
    }
  }
  delay(10);
}
