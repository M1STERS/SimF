# Third-party models

SimF does not ship models published by component vendors. Their licences differ, and
most do not say whether the files may be redistributed. You download the files you need
from the vendor, under the vendor's terms, and put them in this folder. Git ignores
everything here except this file.

This folder is for SimF's own tests. To use a model in your circuits, add it to your models
folder: see [Vendors' models](../../docs/src/vendor-models.md).

## How SimF finds them

A netlist names a model file with `.include` or `.lib`. SimF looks for it next to the
netlist first, then in the library folders it was given:

```
simf run amplifier.cir --lib library/third-party
```

`cargo test` always looks here. A test circuit that needs one of these files is skipped
until the file is present.

## Files the test circuits use

| File | Vendor | Where to get it | Used by |
| --- | --- | --- | --- |
| `UA741.301` | Texas Instruments | The "UA741 PSpice Model" on the [UA741 product page](https://www.ti.com/product/UA741), under *Design & development*. The download is `SLOJ138.ZIP`; copy the `UA741.301` inside it here. | `ua741_op`, `ua741_dc`, `ua741_tran`, `ac_ua741` |
| `lmx58b_lm2904b.lib` | Texas Instruments | The PSpice model of the LMx58B and LM2904B: download [`SLOM472C.ZIP`](https://www.ti.com/lit/mo/slom472c/slom472c.zip) and copy the `lmx58b_lm2904b.lib` inside it here. | `lm358_op`, `lm358_dc`, `lm358_tran`, `lm358_ac` |

After adding a file, `cargo test` runs the circuits that were skipped.

## What SimF can read

Vendor models written for SPICE2, SPICE3 or PSpice work: subcircuits, `.model` cards of
diodes, bipolar transistors, level-1 MOSFETs, switches (`SW`, `CSW`, and PSpice's
`VSWITCH` and `ISWITCH`) and resistors (`RES`), the linear and `POLY` controlled
sources, and behavioral sources (`B`, and `E`/`G` with `VALUE=` or `TABLE`). What SimF
cannot read yet (`LAPLACE` sources, for example) is an error that names the line.
