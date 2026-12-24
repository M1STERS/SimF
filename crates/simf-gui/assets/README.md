# The window's assets

Built into `simf-gui` with `include_bytes!`, but for the licence below; nothing here is read
at run time.

## The app icon

`icon.png` (256 px, the window and taskbar icon) and `simf.ico` (16 to 256 px, the icon
of `simf-gui.exe` on Windows) are made from SimF's own icon by
`tools/icons/make_icons.ps1`. The script clears the nearly transparent pixels at the
edge, gives the half-transparent ones the outline's near-black (the background removal
had left them pure red), and crops the empty margin, so the chip fills small sizes. To
make them again on Windows:

```
powershell -File tools/icons/make_icons.ps1 -Source <the icon>.png -OutDir crates/simf-gui/assets
```

## WebView2's loader

On Windows, `simf-gui.exe` shows a chip's page with WebView2, which is part of Windows. The
crate `webview2-com-sys` links Microsoft's small library that finds it (`WebView2Loader`),
under a 3-clause BSD licence: whoever gives away the `.exe` must give
`WebView2Loader-LICENSE.txt` with it. That text is `LICENSE.txt` of Microsoft's package
`Microsoft.Web.WebView2` 1.0.3650.58. (The crate does not say which version its copy of the
library is from, and it is not that version's file.) The library itself is not in this
repository: cargo downloads it with the crate.

## The fonts

Atkinson Hyperlegible Next (the interface) and Atkinson Hyperlegible Mono (numbers,
values and the serial terminal), by the Braille Institute of America, drawn so that
characters that look alike are told apart. Both are variable fonts; the window uses
Next at weights 400 and 700 and Mono at 400. They are under the SIL Open Font License 1.1 (the
`OFL-*.txt` files beside them), which allows bundling them with software under any
license, SimF's GPL included, as long as the fonts are not sold on their own.

| File | From |
| --- | --- |
| `fonts/AtkinsonHyperlegibleNext-Variable.ttf` | `ofl/atkinsonhyperlegiblenext/AtkinsonHyperlegibleNext[wght].ttf` in [google/fonts](https://github.com/google/fonts) at commit `afbb27a87bc4be2b0005e17c144831438e82ab37` (2026-11-18) |
| `fonts/AtkinsonHyperlegibleMono-Variable.ttf` | `ofl/atkinsonhyperlegiblemono/AtkinsonHyperlegibleMono[wght].ttf` at commit `3a0be2fdd3252b377a0851f0ba01c3609f99b7ab` (2026-11-18) |

The files are unchanged; only their names differ (no brackets).
