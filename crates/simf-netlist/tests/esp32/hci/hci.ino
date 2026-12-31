// Asks the ESP32's Bluetooth controller the Core Specification's reading commands and prints
// each answer. What an ESP32 (revision 3) printed is in crates/simf-radio/tests/hci_esp32.txt,
// without its own address and its random number.
#include "esp_bt.h"
#include "esp32-hal-bt.h"
extern "C" bool btInUse() { return true; }
static QueueHandle_t q;
struct P { uint16_t n; uint8_t d[262]; };
static volatile bool ready = true;
static int got(uint8_t *d, uint16_t n) { static P p; p.n = n; memcpy(p.d, d, n < 262 ? n : 262); xQueueSend(q, &p, 0); return 0; }
static void can() { ready = true; }
static esp_vhci_host_callback_t cb = {can, got};
static void ask(uint16_t op, std::initializer_list<uint8_t> a = {}) {
  uint8_t b[64] = {1, (uint8_t)op, (uint8_t)(op >> 8), (uint8_t)a.size()};
  int n = 4; for (uint8_t x : a) b[n++] = x;
  uint32_t t = micros();
  while (!esp_vhci_host_check_send_available()) delay(1);
  esp_vhci_host_send_packet(b, n);
  static P p;
  Serial.printf("%04x:", op);
  int wait = 60;
  while (xQueueReceive(q, &p, wait)) {
    Serial.printf(" [%lu]", (unsigned long)(micros() - t));
    for (int i = 0; i < p.n; i++) Serial.printf("%02x", p.d[i]);
    wait = 15;
  }
  Serial.println();
}
void setup() {
  Serial.begin(115200); delay(300);
  q = xQueueCreate(16, sizeof(P));
  Serial.printf("start %d\n", btStart());
  esp_vhci_host_register_callback(&cb);
  ask(0x0C03); ask(0x1001); ask(0x1002); ask(0x1003); ask(0x1005); ask(0x1009);
  ask(0x1004, {0}); ask(0x1004, {1}); ask(0x1004, {2});
  ask(0x2002); ask(0x2003); ask(0x2007); ask(0x200F); ask(0x201C); ask(0x2015, {0, 0}); ask(0x2018);
  ask(0x2017, {0xBF,0x01,0xFB,0x9D,0x4E,0xF3,0xBC,0x36,0xD8,0x74,0xF5,0x39,0x41,0x38,0x68,0x4C, 0x13,0x02,0xF1,0xE0,0xDF,0xCE,0xBD,0xAC,0x79,0x68,0x57,0x46,0x35,0x24,0x13,0x02});
  ask(0x2023); ask(0x202F); ask(0x202A); ask(0x2030, {0, 0}); ask(0x2036); ask(0x203A); ask(0x203B); ask(0x204A);
  ask(0x0C14); ask(0x0C23); ask(0x0C19); ask(0x0C44); ask(0x0C55); ask(0x0C58); ask(0x0C6C); ask(0x0C79); ask(0x080E); ask(0x0C15);
  ask(0x0406, {0, 0, 0x13}); ask(0x2013, {0,0, 6,0, 6,0, 0,0, 100,0, 0,0, 0,0}); ask(0x2016, {0, 0}); ask(0x2005, {1,2,3,4,5,0xC6}); ask(0x2005, {1,2,3,4,5,6});
  ask(0x200A, {1}); ask(0x200A, {1}); ask(0x2006, {0x20,0,0x20,0,0,0,0,0,0,0,0,0,0,7,0}); ask(0x200A, {0}); ask(0x200A, {0}); ask(0x2006, {0x10,0,0x10,0,0,0,0,0,0,0,0,0,0,7,0}); ask(0x2006, {0x20,0,0x20,0,3,0,0,0,0,0,0,0,0,7,0});
  ask(0x200E); ask(0x200C, {1, 0}); ask(0x200C, {0, 0}); ask(0x3F77); ask(0x0C63, {0,0,0,0,0,0,0,0}); ask(0x2099); ask(0x200D, {1});
  Serial.println("end");
}
void loop() { delay(1000); }
