# Third-party models

SimF does not ship models published by component vendors. Their licences differ, and
most do not say whether the files may be redistributed. You download the files you need
from the vendor, under the vendor's terms, and put them in this folder. Git ignores
everything here except this file.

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
| `UA741.301` | Texas Instruments | The "UA741 PSpice Model" on the [UA741 product page](https://www.ti.com/product/UA741), under *Design & development*. The download is `SLOJ138.ZIP`; copy the `UA741.301` inside it here. | `ua741_op`, `ua741_dc`, `ua741_tran` |

After adding a file, `cargo test` runs the circuits that were skipped.

## What SimF can read

Vendor models written for SPICE2, SPICE3 or early PSpice work: subcircuits, `.model`
cards of diodes, bipolar transistors and level-1 MOSFETs, and the linear and `POLY`
controlled sources. Newer vendor models often use behavioral sources (`VALUE=`,
`TABLE=`), voltage-controlled switch models (`VSWITCH`) or resistor models; SimF does
not read those yet, and says which line it cannot read.
