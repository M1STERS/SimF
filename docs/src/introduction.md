# Introduction

SimF is an open-source electronics simulator written in Rust. It has its own
simulation engine rather than wrapping SPICE, and aims to:

- simulate analog and digital circuits together,
- run real microcontroller firmware (AVR ATmega328P first, then ESP32-C3) against the
  simulated circuit,
- make new components easy to add: from SPICE model files, from declarative TOML
  files with no Rust, or as native Rust code,
- use all CPU cores, plus the GPU for rendering and for batched runs on machines that
  have one,

This book explains how to extend SimF, how it is built and how to work on it:

- [Writing components](components.md): new parts as TOML files, with no Rust.
- [Architecture](architecture.md): the engine's design and the main abstractions.
- [Roadmap](roadmap.md): the phases of the project and their exit criteria.
