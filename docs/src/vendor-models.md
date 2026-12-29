# Vendors' models

Companies that make chips publish SPICE models of them. SimF ships none: their licences
differ, and most do not allow it. You download the file, under the vendor's terms, and SimF
does the rest. Nothing here uses the network except your browser.

## The parts that need one

These parts are in the parts list from the start, with their symbol and pins, but each runs
only once you have its model:

| Part | Component | File | Where to get it |
| --- | --- | --- | --- |
| UA741 op amp | `ua741` | `UA741.301` | Texas Instruments: `SLOJ138.ZIP`, the "UA741 PSpice Model" under *Design & development* on the [UA741 page](https://www.ti.com/product/UA741) |
| LM358 op amp | `lm358` | `lmx58b_lm2904b.lib` | Texas Instruments: [`SLOM472C.ZIP`](https://www.ti.com/lit/mo/slom472c/slom472c.zip), the model of the LMx58B and LM2904B |

In the window:

1. Place the part and press **Play**. Messages says that its model is missing: click **Get the
   model…** there. (**Place → Get a model** opens the same dialog at any time.)
2. **Open the vendor's page** (or **Download it in your browser**, where the link is the file)
   opens your browser. Read the vendor's terms, which the dialog links to, and download the file.
3. Drop the file on SimF's window, or click **Choose the file…**. There is no need to unpack a
   ZIP file.

SimF checks the file, keeps a copy of the model, and the part runs. If the file is not the
version SimF was tested with, it says so and asks: vendors do update their files.

On the command line, `simf models` lists the same models with where to get them, and
`simf models add SLOJ138.ZIP` adds one.

## Any other model

Drop a `.lib`, `.mod` or `.sub` file, or the ZIP file it came in, on the window, or use
**Place → Add a model file…**. Choose one of its subcircuits and a name. SimF writes a component
file for it, and the part is in the parts list under **Added models**, drawn as a box with the
model's own pins. Pins whose names a component cannot have are renamed: `IN+` becomes `INp`,
`IN-` becomes `INn`, and `1` becomes `p1`.

Many old models only number their pins, and say in a drawing in the comments above the `.subckt`
line what each number is. SimF reads the usual drawing, a label for each pin with bars under it,
and names the pins `inp`, `inn`, `vcc`, `vee` and `out`, or as the label says. If the drawing does
not fit the pins one by one, they keep their numbers: look in the comments of the file. The dialog
shows each pin with its number.

```sh
simf models add opamp.zip --subcircuit OPA1 --name my_opamp
```

You can edit the component file afterwards, for example to give the part a symbol (see
[Writing components](components.md#subcircuit-a-vendors-model)).

What SimF can read is in [the list of `library/third-party`](https://github.com/M1STERS/SimF/blob/main/library/third-party/README.md#what-simf-can-read).
It builds the part before it adds it, so a model with something it does not support is refused
at once, with the line of the file where SimF knows it. It does not simulate it: whether the model behaves as the
chip does is for you to check against the datasheet.

## Where they are kept

In your models folder, which **Place → Open the models folder** opens:

- Windows: `%APPDATA%\SimF\models`
- a portable SimF: `SimF-data\models`, beside the program
- elsewhere: `SimF/models` in `$XDG_DATA_HOME`, or in `~/.local/share`
- or the folder that the environment variable `SIMF_MODELS_DIR` names.

SimF looks there last, for components and for included files: those beside the circuit, or in
a `--lib` folder, win. A part you added uses the model file beside its own `.toml` file, before
any other. A schematic you share does not carry the model: who opens it needs to
get it too.

To delete a model, right-click its part in the parts list, or use **Place → Delete a model**. SimF
says which files it will delete, and asks. A model file that another part, or another model, may
use stays, and SimF names the components made with the part, which stop working. The file you downloaded is not touched.

## What SimF checks

A downloaded file is not trusted:

- It may be up to 20 MB, and so may a model unpacked from it.
- ZIP files that are damaged, encrypted, or of the kind for very large archives (ZIP64) are
  refused, each with its own message. So are models encrypted for another simulator.
- Paths inside a ZIP file are never used, and nothing in one is ever run.
- A model that includes another file by a path is refused.
- For the models of the table above, the file's SHA-256 is compared with that of the version
  SimF was tested with.
- A file with other contents in your models folder is replaced only if you say so.
