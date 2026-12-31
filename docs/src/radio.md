# Wi-Fi and Bluetooth

An ESP32 or an ESP32-C3 in a live run can use its radio: serve a web page, join a network, talk to a
phone by Bluetooth, or to another board of the circuit. All of it happens inside SimF. The network and
the phone are simulated, and the chip never reaches your computer's Wi-Fi, its Bluetooth or the Internet.

Each of these examples is on the start page or in **File → Examples → More**, and needs no library:

| Example | What to try |
| --- | --- |
| **ESP32: a smart room on a web page** | Play, then **Open in browser** in the Network tab. Colour the lights and move the blind; turn **Automatic** on, and make the room dark or hot with the sensors' knobs |
| **ESP32-C3 DevKit: thermostat** | The same way to its page. Change the target there or with the two buttons, turn the LM35's knob, and press RST: the target is still there |
| **ESP32: a car driven by Bluetooth** | Play, then **Look for devices** in the Phone tab, and connect to "SimF car". Write `forward` or `left 50` to **Drive**, listen to **Distance**, and bring the wall nearer with the sensor's knob |
| **ESP32: a console by Bluetooth** | The same, with "SimF console": then write `help` |
| **Two ESP32: a camera head and its remote** | Play, and move the joystick on the sheet |
| **ESP32-C3 DevKit: battery monitor by Bluetooth** (Rust) | Connect to "SimF battery", and turn the knob, which plays the cell |
| **ESP32-C3 DevKit: a web page over Wi-Fi** (Rust) | Play, then **Open in browser** |

A page may have stylesheets, scripts, pictures and requests of its own, as on a board: what the browser
asks for, the program serves. The smart room and the thermostat keep theirs in files beside the
sketch (`page.h`, `style.h`, `script.h`): change one, save it, and the board is built again with it.
What a page takes from the Internet (a font, a library from a CDN) comes through your browser's own
connection, not through the chip; on a board, a phone joined to the chip's own network may have none.

![The smart room playing, and beside it its page in a browser: it is dark and hot, so the room has put its lights on and closed the blind](images/smart-room.png)

## What programs can use

| | ESP32 | ESP32-C3 |
| --- | --- | --- |
| Wi-Fi: access point, station, both, scans | Arduino | Arduino, Rust (esp-radio 1.0.0-beta.1) |
| ESP-NOW | Arduino | Arduino |
| Bluetooth Low Energy | Arduino (the core's `BLE` library, NimBLE-Arduino) | Arduino (the same two), Rust (trouble-host 0.7) |
| Bluetooth Classic: a serial line (`BluetoothSerial`) | Arduino | the chip has none |

Arduino means Espressif's core `esp32:esp32` 3.3.12, the version SimF was tested with. Another version may
carry another version of the radio's driver: then the run stops and says so.

A program carries Espressif's radio driver as compiled code, for hardware that Espressif does not document.
SimF does not run that code. Where the program calls a function of the driver, SimF does what its
documentation says. Everything above the driver is your program's own, and runs as on a board: the network
stack, the web server, the Bluetooth host and its libraries.

## The network

[A chip's page](gui-live.md#a-chips-page) says how to open a chip's web page. In a live run each chip has a
network of its own around it:

- SimF joins the chip's access point as one device, and is the router of a network the chip joins. It lends
  addresses by DHCP.
- **There is no Internet.** A name is not found, an address outside is answered "network unreachable", and
  Messages says so once for each. The time from an NTP server or a weather service does not come.
- A station finds a network with the name the program looks for, and any password is taken, unless the
  Network tab names a network. If another board of the circuit makes a network with that name, the station
  joins that board, and there the password must be right.
- Programs that send their visitor to the chip's own address, as WiFiManager's sign-in page does, work too:
  SimF turns that address into its own.

## The phone

Once a program uses Bluetooth, the drawer at the bottom has a **Phone** tab. It is a phone of the
simulation, near every board.

![The Phone tab connected to the robot car: Drive is "forward 60", Lights is "on", and on the sheet both motors turn and the lamp glows](images/phone-tab.png)

- **Look for devices** lists what it finds: name, address, signal, and what the device tells of itself.
  **Connect** connects.
- **A Bluetooth LE device** shows its services and their values. **Read** reads a value, **Listen** follows
  it, and a value the device lets you write has a field: text, or bytes with **hex** on. A value is shown as
  text if it is some, as a number if it has up to four bytes (the lowest first), and byte by byte.
- **A Bluetooth serial device** is a terminal. Enter or **Send** sends the line, with a line feed at its end.
- **Pairing**: when the device asks for its number, type it; when both show one, say whether it is the same.
  The phone remembers whom it paired with until **Forget pairings**, or the end of the run.
- **The devices beside the phone** are for programs that look for one: "SimF beacon", which only tells that
  it is there, and "SimF heart rate", a sensor laid out as Bluetooth's Heart Rate Profile. Its slider sets
  the rate it tells.

## Two boards

Boards of the same circuit hear each other: by ESP-NOW, by Wi-Fi (one makes the network, the other joins
it) and by Bluetooth. Each board has its own address, so that nothing has to be set. To give one a certain
address, write it in its `mac`.

## What is different on a board

SimF's radio is a model. **That a program works here does not prove that it works on a board.**

- There is no range, noise or interference. Every packet arrives, and the signal is always as strong.
- Times are assumed where Espressif gives none: 200 µs for each Wi-Fi frame whatever its length, 50 ms to
  join a network, 100 ms for a scan, and 100 µs from one board of the circuit to another.
- Two libraries that are not in Espressif's core were tried by hand, with these versions: NimBLE-Arduino 2.6.1 (its
  server example, with SimF's phone, on both chips) and WiFiManager 2.0.17 (its sign-in page). SimF's own tests do
  not repeat them.
- What the ESP32's Bluetooth controller answers was compared with a real ESP32's. The ESP32-C3's was not: no
  such board was at hand.
- **Not simulated:**
  - for Wi-Fi: enterprise networks, WPS, the sniffer and mesh;
  - for Bluetooth LE: extended advertising (Bluetooth 5's), speeds other than 1 Mb/s, and the newer pairing
    (LE Secure Connections). The phone pairs the older way, and a device that takes only the newer one does
    not pair;
  - for Bluetooth Classic: sound, voice, and pairing with a PIN.
- A function of the driver that SimF does not answer stops the run, with its name.
- SimF finds the driver by its functions' names: do not `strip` the program.
- In a batch run (`simf run`, Run for…) no phone and no network answer. Boards of the circuit still hear
  each other.
- **Speed**: on the ESP32, a program with Wi-Fi or Bluetooth on gives the computer more to do than one
  without.
