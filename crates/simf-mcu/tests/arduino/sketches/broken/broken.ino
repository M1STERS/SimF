// SimF's test sketch with two compile errors: a missing semicolon on line 6 (which
// the compiler reports at the `}` of line 7) and a function that does not exist
// (line 10). `cargo xtask regen-arduino` compiles it to
// record arduino-cli's errors (compile-error.json).
void setup() {
  pinMode(13, OUTPUT)
}

void loop() {
  undefinedThing(3);
}
