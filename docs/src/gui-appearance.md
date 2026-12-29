# Themes and appearance

**View → Appearance…** (Ctrl+,) opens a panel at the window's right, in the place of the
property pane. Each change shows at once on your own circuit, during a live run too, and
changes nothing but the look: no file of yours, no result. The start page has a button for
it, and **View → Theme** changes the theme alone.

![The Appearance panel beside a circuit, in the theme SimF Light](images/appearance.png)

## The themes

| Theme | Look |
| --- | --- |
| **SimF** | Navy, orange and cyan: the window's own look, and what it wears until you choose |
| **SimF Light** | A white sheet, with the orange and the cyan made darker so that they read on it |
| **Blueprint** | Pale lines on deep blue |
| **Graphite** | Neutral greys; what you touch is blue, what the circuit tells you is green |
| **High contrast** | Black, white and few strong colours |

In each, one colour is for **what you touch** and another for **what the circuit tells
you**. Tests check each theme: its texts read at 4.5:1 or more on what they lie on (High
contrast: 7:1), and its traces at 3:1 (the limits of WCAG 2.2 for texts and for lines). One
place has less: the match that Find is on is bright, to stand out, and the code there reads
at 2.8:1 or more (High contrast: 4.5:1).
Warnings differ in lightness from what you touch, and voltages from currents. The traces
are told apart in a published simulation of colour blindness, with two exceptions, both in
the SimF theme: without the eye's red cones the fifth trace and the seventh look alike, and
without the green ones the first and the fifth. An oscilloscope's four channels are told
apart in every theme.

**Same as the system** wears one theme while your system is light and another while it is
dark: SimF Light and SimF, until you choose others. The theme you click is for how the
system is at that moment. If you turn this on after the system changed while SimF was
open, SimF may only notice at the next change or the next start.

## Your own theme

SimF's own themes never change. **Customize** makes a copy that is yours:

- **Main colours** are the 12 that matter most. The others follow from them: change *What
  you touch*, and the main button and the tint behind a selected row change with it.
- Press a colour's square to pick from a palette, or type its number (`#FD9222`).
- **All the other colours** are there too, folded away: the traces, the code editor's, the
  edges. One you set stops following; the arrow beside it lets it follow again.
- **Hard to read** lists the colours that lack contrast. **Fix** makes one lighter or
  darker until it reads, and keeps its hue as far as a screen can show it. You may leave it
  as it is: it is your theme.
- **Undo change** and **Redo change** go through your changes until you close the window;
  **Reset colours** goes back to the theme you started from.

The panel itself is drawn in the colours of the SimF theme you started from, so that a
theme in which nothing can be read can still be repaired there. If even the menus cannot
be read, Ctrl+, opens the panel, and this starts SimF in its own look:

```sh
simf-gui --theme simf
```

`--theme` takes any theme's name. It lasts until you close the window or choose another.

## Sharing a theme

**Export…** writes the theme to a file, and **Import…** reads one. It is a small text file
of names and colours; nothing in it runs:

```toml
format = 1
name = "Night shift"
base = "blueprint"

[colors]
sheet = "#101820"
touch = "#FFB35C"
```

`base` is the theme of SimF's it started from (`simf`, `simf-light`, `blueprint`,
`graphite` or `high-contrast`). The colours it does not have follow from those it has.
A file with a mistake is not imported, and SimF says which line is wrong. A colour that
this SimF does not know is not used, with a note, and stays in the file.

## The other choices

- **Interface size**: 80 to 200 %, also with Ctrl and + or −; Ctrl+0 is 100 %.
- **Grid of the sheet**: dots, lines or nothing. Parts keep to the grid either way.
- **Screens of the instruments**: always dark, as on a bench, or as the theme. It makes a
  difference in light themes only.

A lit LED keeps its own colour in every theme: it is the part's. On a light sheet it has
an edge, so that a pale light can be seen.

## Where they are kept

In your settings folder, `%APPDATA%\SimF` on Windows, `$XDG_CONFIG_HOME/SimF` or
`~/.config/SimF` elsewhere (a portable SimF's is `SimF-data`, beside the program): the choices in `settings.toml`, each theme of yours in
`themes`. The window's size and its panels are in `settings.toml` too, written when the
window closes. A `settings.toml` that
cannot be read gives SimF's own look, and is renamed to `settings.bad.toml` before another is
written. A damaged theme is left as it
is, and the panel says what is wrong with it.
