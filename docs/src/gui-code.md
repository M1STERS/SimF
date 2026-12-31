# The Code tab

A microcontroller's program is written in the window: **Circuit** and **Code**, at the
left of the toolbar, change what its centre shows. Play, the Serial monitor and
Messages stay where they are, and a live run goes on while you change from one to the
other.

![The Code tab: a sketch, and the names that may come after Serial and a point](images/code-tab.png)

## A program from nothing

Place an Arduino board, an ATmega328P, an ATmega2560, an ESP32 or an ESP32-C3 on the sheet, select it, and press
**New…** beside its `firmware`. It asks for a name, makes the program beside the
schematic (one with no file yet is saved first), and opens it in the Code tab:

- for an Arduino board, an ESP32 board or their chips alone, an empty sketch, `blink/blink.ino`;
- for an ESP32-C3, what you choose: a small Rust project (esp-hal on embassy), `blink`, with its
  crates' versions pinned, or an empty Arduino sketch. The Rust project's first build downloads its
  crates once.

It never writes over a file or folder that is there. Undo takes the program from the part
again; its files stay on the disk.

For a program you already have, **Browse…** or **Folder…** picks it, and **Edit code**
opens it here (see [Firmware](gui-live.md#firmware)).

## Files

The box at the left names the part whose program is shown; with several boards, it
chooses among them. The program's files have a tab each beside it, with an orange dot
while they have changes not saved:

- a sketch's `.ino`, `.cpp`, `.c`, `.h`, `.hpp` and `.s` files in its own folder (not
  those in folders inside it);
- a Cargo project's `.rs` files in `src`, `Cargo.toml`, `build.rs`, linker scripts, and its
  `.cargo` and toolchain files.

**+** adds a file. Its files can also be made, changed or deleted by another program:
the tabs follow within a second. A file open here that another program changed is read
again, unless it has changes of yours. Then a bar asks: **Reload** takes the other text,
**Keep mine** keeps yours, and nothing is written until you choose.

A file keeps its line endings and its byte-order mark. One that is not UTF-8 text is not
opened here: **Open outside** opens it in the system's editor. A file of more than 5,000
lines is shown without colours.

## Keys

| Key | What it does |
| --- | --- |
| **Ctrl+S** | saves the file shown |
| **Ctrl+Z**, **Ctrl+Y** | undo and redo, for each file apart; the schematic's are on the Circuit tab |
| **Tab**, **Shift+Tab** | indent and unindent the lines selected |
| **Enter** | a new line, as far in as the one above |
| **Ctrl+/** | makes the lines comments, or code again |
| **Ctrl+F**, **F3**, **Shift+F3** | find; the next match, the one before |
| **Ctrl+H** | replace; **Replace all** is one step for undo |
| **Ctrl+G** | go to a line |
| **Esc** | closes the bar, or leaves the text; pressed again, stops the run |
| **Ctrl+Space** | offers the names that may come next ([Completion](#completion)) |
| **F5** | Play |

## Play and saving

Every way of starting a run (Play, Run for…, an analysis, a probe that needs one) saves
the programs' files first, then builds them: what runs is what you see. If a file cannot
be saved, as another program changed it, nothing runs, and the file is shown.

The code can be edited during a live run. **Ctrl+S** builds it and starts the run again
from 0 s, as an upload resets a board. With nothing running, it builds in the background
and says how it went.

New, Open and closing the window ask about code not saved as they do about the
schematic, naming the files.

## Errors

When a program does not build, each line with an error is marked red, or yellow for a
warning, with the compiler's message beside it; the pointer on the message shows all
that is said of that line. **Show** in Messages goes to the place, in whichever file it
is. In a library's or another crate's file, that file gets a tab while it is shown
or has changes not saved, and a run saves it too; what you change there is changed for
every program that uses it.

The marks move with their lines as you type above them, also while the build is still
going on, and go at the next build.

## Completion

As you type a name, or after `.`, `->` or `::`, a list offers what may come next, with
its type. **Up** and **Down** choose, **Tab** or **Enter** accepts, a click too, and
**Esc** closes it (it stops no run, and the list stays closed for that name).
**Ctrl+Space** opens it anywhere in the code, and for a header's name after
`#include <`. Rest the pointer on a name for half a second to see what it is, with its
documentation if it has any.

A function comes with its parentheses, and the cursor between them: `Serial.println()`.
It goes after them if the function takes nothing, as `Serial.available()`. When you type
the `)` yourself at the end, the cursor goes over the one that is there. Parentheses that
already follow the name are not written again.

Two programs that are not SimF's read the code for this. Without them the editor works
the same, without the list. A variable that names one that does not start gets a message.

- **For sketches: `clangd`.** The Arduino IDE 2 brings it. SimF uses the one that the
  variable `SIMF_CLANGD` names, one in `PATH`, or the IDE's, and starts it by itself when
  a sketch is shown. The first names take some seconds: arduino-cli first says how the
  sketch is compiled, and says it again when you add a library, change the board, or save
  another `#include`. Until you save a new `#include`, its library's names may be missing.
- **For Cargo projects: `rust-analyzer`.** It uses about 2 GB of memory, so it starts only
  when you press **Start completion**, at the right of the files. It then reads the whole
  project: half a minute or more, and longer the first time. SimF uses the one that
  `SIMF_RUST_ANALYZER` names, or that of the project's Rust; without one, a message says
  how to install it (`rustup component add rust-analyzer`). One runs at a time: starting it
  for another project ends the first.

Both end with the window or when you open another circuit. If one stops twice, it is left
off and a message says so.

What clangd finds wrong in a sketch is not shown: it is another compiler than the one that
builds it. The errors at the lines and in Messages are the building compiler's own.

## Libraries

Below the code, beside Messages, the **Libraries** tab adds the libraries a program
uses. What it shows depends on the program.

### For a sketch

arduino-cli does the work, the one that builds the sketch, and in the same libraries
folder: what you install here is there in the Arduino IDE too, and the other way round.

- **Used by this sketch**: the libraries its last build used, with their versions. One
  that "comes with the board", as EEPROM does, needs no installing.
- **Installed**: **Include** writes the library's `#include` lines at the top of the file
  shown, those it does not have yet. **Update to …** appears when the list has a newer
  version. **Remove** asks first, since your other sketches may use the library; the
  libraries it brought with it stay. The list is read again when you open the tab or come
  back to the window, so what you install in the Arduino IDE meanwhile shows.
- **The search** looks in Arduino's list of libraries. Choose one to see its author, what
  it is for and its versions, and which others **Install** will install or change with it.
  One that says it is not made for your board is marked, and can still be installed.

The day of the list is at the foot; **Update the list** downloads it again.

When a build stops because a header is missing (`Servo.h: No such file or directory`),
Messages has a **Find a library** button beside the error. It searches for that name.

A library command and a sketch's build wait for each other: a file saved meanwhile is
built once the command ends. What goes wrong (no network, a name
that the list does not have) is shown as arduino-cli says it.

### For a Cargo project

The tab lists the crates of the project's `Cargo.toml`, as it is being typed, and
searches crates.io with cargo. Choose a crate to see what it is for and its features,
then **Add** it: cargo writes it in `Cargo.toml` (`cargo add`), and **Remove** takes it
out (`cargo remove`). Changes of yours to `Cargo.toml` are saved first. While cargo
edits it, it is not saved from here; if you type in it meanwhile, a bar asks which text
to keep ([Files](#files)). The project then builds once, as after any change to its
files.

For a crate that is there already, **Change** asks for the version in the box and turns
on the features you check. cargo keeps those it has: to turn one off, edit `Cargo.toml`.
Some crates are listed, and changed in `Cargo.toml` only: those from a folder, from git,
from another registry or from the workspace, those the project gives another name, and
those for some targets only (`[target.….dependencies]`).

The ESP32-C3's programs run without Rust's standard library, so a crate must work
without it (`no_std`). SimF cannot tell which do: the crate's own page says so.
