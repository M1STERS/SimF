//! Opening downloaded files. The archives are made here, byte by byte as the ZIP
//! specification says (APPNOTE.TXT 6.3.10, sections 4.3.7, 4.3.12 and 4.3.16), so that they
//! can also be made wrong. No vendor's file and no network is needed.

use std::io::Write;
use std::path::Path;

use flate2::Compression;
use flate2::Crc;
use flate2::write::DeflateEncoder;
use simf_models::{MAX_FILE, ModelFile, OpenError, open_bytes};

const MODEL: &str = "* an amplifier\n.subckt AMP IN+ IN- OUT\nE1 OUT 0 IN+ IN- 1000\nR1 IN+ IN- 1meg\n.ends\n.subckt BUF A Y\nE1 Y 0 A 0 1\nR1 A 0 1meg\n.ends\n";

/// A file to put in an archive, and what the archive says of it.
struct File {
    name: String,
    contents: Vec<u8>,
    method: u16,
    flags: u16,
    /// Says this checksum or size instead of the right one.
    crc: Option<u32>,
    size: Option<u32>,
}

fn file(name: &str, contents: impl AsRef<[u8]>) -> File {
    File {
        name: name.into(),
        contents: contents.as_ref().to_vec(),
        method: 8,
        flags: 0,
        crc: None,
        size: None,
    }
}

fn zip(files: &[File]) -> Vec<u8> {
    zip_with(files, b"")
}

fn zip_with(files: &[File], comment: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut list = Vec::new();
    for f in files {
        let packed = if f.method == 8 {
            let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
            encoder.write_all(&f.contents).unwrap();
            encoder.finish().unwrap()
        } else {
            f.contents.clone()
        };
        let mut crc = Crc::new();
        crc.update(&f.contents);
        // From "version needed" to "extra field length": the same in both headers.
        let mut common = Vec::new();
        for v in [20, f.flags, f.method, 0, 0] {
            common.extend(u16::to_le_bytes(v));
        }
        for v in [
            f.crc.unwrap_or(crc.sum()),
            packed.len() as u32,
            f.size.unwrap_or(f.contents.len() as u32),
        ] {
            common.extend(v.to_le_bytes());
        }
        common.extend((f.name.len() as u16).to_le_bytes());
        common.extend(0u16.to_le_bytes());

        let at = out.len() as u32;
        out.extend(b"PK\x03\x04");
        out.extend(&common);
        out.extend(f.name.as_bytes());
        out.extend(&packed);

        list.extend(b"PK\x01\x02");
        list.extend(20u16.to_le_bytes());
        list.extend(&common);
        // Comment length, disk, internal and external attributes.
        list.extend([0; 10]);
        list.extend(at.to_le_bytes());
        list.extend(f.name.as_bytes());
    }
    let at = out.len() as u32;
    out.extend(&list);
    out.extend(b"PK\x05\x06");
    out.extend([0; 4]);
    for _ in 0..2 {
        out.extend((files.len() as u16).to_le_bytes());
    }
    out.extend((list.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend((comment.len() as u16).to_le_bytes());
    out.extend(comment);
    out
}

fn open(bytes: Vec<u8>) -> Result<Vec<ModelFile>, OpenError> {
    open_bytes("download.zip", bytes, Path::new("models"))
}

fn names(models: &[ModelFile]) -> Vec<&str> {
    models.iter().map(|m| m.name.as_str()).collect()
}

#[test]
fn a_model_is_found_stored_or_compressed() {
    for method in [0, 8] {
        let bytes = zip_with(
            &[
                file("readme.txt", "Thank you"),
                file("models/", ""),
                File {
                    method,
                    ..file("models/amp.lib", MODEL)
                },
            ],
            b"a comment PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0 with an end of an empty archive in it",
        );
        let models = open(bytes).unwrap();
        assert_eq!(names(&models), ["amp.lib"], "method {method}");
        assert_eq!(models[0].bytes, MODEL.as_bytes());
        let found = models[0].subcircuits.as_ref().unwrap();
        let found: Vec<(&str, String)> = found
            .iter()
            .map(|s| (s.name.as_str(), s.nodes.join(" ")))
            .collect();
        assert_eq!(
            found,
            [("AMP", "IN+ IN- OUT".into()), ("BUF", "A Y".into())]
        );
        assert!(!models[0].is_tested());
        assert_eq!(models[0].known(), None);
    }
}

#[test]
fn a_model_that_is_not_in_an_archive_is_found_too() {
    let models = open_bytes("amp.lib", MODEL.into(), Path::new("models")).unwrap();
    assert_eq!(names(&models), ["amp.lib"]);
    // UTF-16, as some programs write it.
    let wide: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(MODEL.encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let models = open_bytes("amp.lib", wide, Path::new("models")).unwrap();
    assert_eq!(models[0].subcircuits.as_ref().unwrap().len(), 2);
    for other in ["", "a letter that speaks of a .subckt", ".model D D(IS=1)"] {
        let e = open_bytes("x.txt", other.into(), Path::new("models")).unwrap_err();
        assert_eq!(e, OpenError::NoModel, "{other}");
    }
}

/// Whatever is missing at the end, an archive is refused: never read in part.
#[test]
fn an_archive_cut_at_any_length_is_refused() {
    let bytes = zip(&[file("a.lib", MODEL), file("b.txt", "text")]);
    assert!(open(bytes.clone()).is_ok());
    for length in 4..bytes.len() {
        match open(bytes[..length].to_vec()) {
            Err(OpenError::Damaged(_)) => {}
            other => panic!("{length} of {} bytes: {other:?}", bytes.len()),
        }
    }
}

/// Any one byte changed gives an error or the same model: never another, and never a panic.
#[test]
fn an_archive_with_any_byte_changed_never_gives_another_model() {
    let bytes = zip(&[file("a.lib", MODEL)]);
    for at in 0..bytes.len() {
        for flip in [0x01, 0x80, 0xFF] {
            let mut changed = bytes.clone();
            changed[at] ^= flip;
            if let Ok(models) = open(changed) {
                assert_eq!(models.len(), 1, "byte {at}");
                assert_eq!(models[0].bytes, MODEL.as_bytes(), "byte {at}");
            }
        }
    }
}

#[test]
fn each_kind_of_bad_archive_has_its_own_message() {
    let message = |bytes: Vec<u8>| open(bytes).unwrap_err().to_string();
    let with = |f: File| zip(&[f]);

    let checksum = message(with(File {
        crc: Some(1),
        ..file("a.lib", MODEL)
    }));
    assert!(
        checksum.contains("checksum of `a.lib` is wrong"),
        "{checksum}"
    );

    let password = message(with(File {
        flags: 1,
        ..file("a.lib", MODEL)
    }));
    assert!(password.contains("`a.lib` in the ZIP file needs a password"));

    // 14 is LZMA.
    let packing = message(with(File {
        method: 14,
        ..file("a.lib", MODEL)
    }));
    assert!(packing.contains("packed in a way SimF does not read"));

    // It says it is small, and is not.
    let lies = message(with(File {
        size: Some(10),
        ..file("a.lib", MODEL)
    }));
    assert!(lies.contains("another size than its list says"), "{lies}");

    let nested = message(zip(&[
        file("readme.txt", "text"),
        file("inner.zip", zip(&[file("a.lib", MODEL)])),
    ]));
    assert!(nested.contains("another ZIP file, `inner.zip`"), "{nested}");

    // ZIP64: the marks of numbers that are elsewhere (4.4.1.4), and its locator.
    let good = zip(&[file("a.lib", MODEL)]);
    let end = good.len() - 22;
    for at in [end + 10, end + 12, end + 16] {
        let mut large = good.clone();
        large[at..at + 4].fill(0xFF);
        assert_eq!(open(large), Err(OpenError::Zip64), "{}", at - end);
    }
    let mut located = good[..end].to_vec();
    located.extend(b"PK\x06\x07");
    located.extend([0; 16]);
    located.extend(&good[end..]);
    assert_eq!(open(located), Err(OpenError::Zip64));

    assert_eq!(open(zip(&[])), Err(OpenError::NoModel));
}

#[test]
fn too_large_a_file_is_refused_before_it_is_unpacked() {
    let limit = MAX_FILE as usize;
    assert_eq!(
        open_bytes("a.lib", vec![b' '; limit + 1], Path::new("m")),
        Err(OpenError::TooLarge)
    );
    // An archive says how large its files are: it is believed at once, and checked when they
    // are unpacked (`lies`, above).
    let says = |name: &str, size: usize| File {
        size: Some(size as u32),
        ..file(name, MODEL)
    };
    // One of the models SimF knows, so it is wanted.
    assert_eq!(
        open(zip(&[says("UA741.301", limit + 1)])),
        Err(OpenError::UnpacksTooLarge(Some("UA741.301".into())))
    );
    // Another is passed over, as any large file that comes with a model.
    let models = open(zip(&[says("manual.pdf", limit + 1), file("a.lib", MODEL)])).unwrap();
    assert_eq!(names(&models), ["a.lib"]);
    // Many that are not too large one by one.
    let many: Vec<File> = (0..6).map(|k| says(&format!("{k}.txt"), limit)).collect();
    assert_eq!(open(zip(&many)), Err(OpenError::UnpacksTooLarge(None)));
    // And of files with the names of models SimF knows, in folders of their own.
    let many: Vec<File> = (0..6)
        .map(|k| says(&format!("{k}/UA741.301"), limit))
        .collect();
    assert_eq!(open(zip(&many)), Err(OpenError::UnpacksTooLarge(None)));
    // Nor very many files, however small.
    let many: Vec<File> = (0..10_001).map(|k| file(&format!("{k}.txt"), "")).collect();
    assert_eq!(open(zip(&many)), Err(OpenError::UnpacksTooLarge(None)));
    assert_eq!(open(zip(&many[..10_000])), Err(OpenError::NoModel));
    // Zeros pack a thousand times smaller: what unpacks to more than it says stops there.
    let bomb = open(zip(&[File {
        size: Some(100),
        ..file("UA741.301", vec![0; 4 << 20])
    }]));
    assert!(matches!(bomb, Err(OpenError::Damaged(_))), "{bomb:?}");
}

#[test]
fn paths_in_an_archive_are_not_used() {
    let models = open(zip(&[
        file("../../../evil.lib", MODEL),
        file("C:\\Windows\\other.lib", format!("{MODEL}*\n")),
        file("/etc/third.lib", format!("{MODEL}**\n")),
        file("a/..", format!("{MODEL}***\n")),
        // The same file twice counts once.
        file("copy/evil.lib", MODEL),
    ]))
    .unwrap();
    assert_eq!(
        names(&models),
        ["evil.lib", "other.lib", "third.lib", "model_"]
    );
}

/// A known model is found by its name wherever it is in the archive, and the rest is left.
#[test]
fn a_known_model_is_taken_alone() {
    let models = open(zip(&[
        file("other.lib", MODEL),
        file("pspice/ua741.301", MODEL),
    ]))
    .unwrap();
    assert_eq!(names(&models), ["UA741.301"]);
    assert_eq!(models[0].known().unwrap().component, "ua741");
    // Our own stand-in is not the version SimF was tested with.
    assert!(!models[0].is_tested());
}

#[test]
fn a_model_simf_cannot_read_says_why() {
    let why = |text: &str| {
        let models = open_bytes("a.lib", text.into(), Path::new("models")).unwrap();
        models[0].subcircuits.clone().unwrap_err()
    };
    for mark in [
        "**$ENCRYPTED_LIB\n**$INTERFACE\n.subckt A 1 2\n",
        ".subckt A 1 2\n$CDNENCSTART\nabcdef\n.ends\n",
        ".subckt A 1 2\n.prot\nabc\n.unprot\n.ends\n",
        "* LTspice Encrypted File\n",
    ] {
        assert!(why(mark).starts_with("it is encrypted"), "{mark}");
    }
    assert_eq!(
        why(".subckt A 1 2\nR1 1 2 1\n"),
        "a.lib line 1: `.subckt A` has no `.ends`"
    );
    for path in [
        "\\\\server\\share\\x.lib",
        "\"C:\\models\\x.lib\"",
        "../x.lib",
        "/etc/passwd",
    ] {
        for command in [".include", "  .INC", ".lib"] {
            let e = why(&format!(
                "{command} {path}\n.subckt A 1 2\nR1 1 2 1\n.ends\n"
            ));
            assert!(e.contains("includes a file by its path"), "{e}");
            assert!(e.contains(path.trim_matches('"')), "{e}");
        }
    }
    // However the line is written: nothing outside the file's folder is looked at.
    for line in [
        ".include\n+ \\\\server\\share\\x.lib",
        ".include,\\\\server\\share\\x.lib",
        ".include(\\\\server\\share\\x.lib)",
        ".include=//server/share/x.lib",
        "\".include\" //server/share/x.lib",
        ".lib //server/share/x.lib TT",
        ".lib\n+ C:x.lib TT",
    ] {
        let text = format!("{line}\n.subckt A 1 2\nR1 1 2 1\n.ends\n");
        let models = open_bytes("a.lib", text.into(), Path::new("models")).unwrap();
        // Read as something else than an include it may be a mistake or nothing.
        if let Err(e) = &models[0].subcircuits {
            assert!(!e.contains("cannot find"), "{line}: {e}");
        }
    }
}

/// Text made to take SimF down gets a message, and soon. On a small stack, as the window's.
#[test]
fn a_model_made_to_do_harm_is_refused() {
    let doubled = {
        let mut text = String::from(".subckt S0 1 2\nR1 1 2 1\n.ends\n");
        for k in 1..=40 {
            let j = k - 1;
            text += &format!(".subckt S{k} 1 2\nX1 1 2 S{j}\nX2 1 2 S{j}\n.ends\n");
        }
        text + ".subckt A 1 2\nX1 1 2 S40\n.ends\n"
    };
    let functions = |body: &str, last: usize| {
        let mut text = String::from(".func f0(x) {x+1}\n");
        for k in 1..=last {
            let j = (k - 1).to_string();
            text += &format!(".func f{k}(x) {{{}}}\n", body.replace('J', &j));
        }
        text + &format!(".subckt A 1 2\nB1 1 2 V=f{last}(V(1))\n.ends\n")
    };
    let chain = {
        let mut text = String::from(".param p0=1\n");
        for k in 1..=5000 {
            text += &format!(".param p{k}={{p{}+1}}\n", k - 1);
        }
        text + ".subckt A 1 2\nR1 1 2 {p5000}\n.ends\n"
    };
    let formula = |f: String| format!(".subckt A 1 2\nR1 1 2 {{{f}}}\n.ends\n");
    let nested = format!(
        "{}{}",
        ".subckt A 1 2\n".repeat(100_000),
        ".ends\n".repeat(100_000)
    );
    // A name copied to all that is inside its instance, as an instance and in a formula.
    let long = "a".repeat(1_000_000);
    let resistors = "R1 1 3 1\n".repeat(1000);
    let named = format!(".subckt B 1 2\n{resistors}.ends\n.subckt A 1 2\nX{long} 1 2 B\n.ends\n");
    let node = format!(".subckt B 1 2\n{resistors}.ends\n.subckt A 1 2\nX1 {long} 2 B\n.ends\n");
    let read = format!(
        ".func f(x) {{x{}}}\n.subckt A 1 2\nB1 1 2 V=f(V({long}))\n.ends\n",
        "+x".repeat(600)
    );
    let defaults = {
        let list: String = (0..20_000).map(|k| format!(" p{k}=1")).collect();
        let uses = "X1 1 2 B\n".repeat(2000);
        format!(".subckt B 1 2{list}\nR1 1 2 1\n.ends\n.subckt A 1 2\n{uses}.ends\n")
    };
    let cases = [
        ("an instance's name", named, "too large to work out"),
        ("a node's name", node, "too large to work out"),
        ("a name in a formula", read, "too large to work out"),
        ("defaults", defaults, "too large to work out"),
        ("subcircuits", doubled, "too large to work out"),
        (
            "doubling",
            functions("fJ(x)+fJ(x)", 60),
            "too large to work out",
        ),
        (
            "arguments",
            functions("fJ(x+x)", 60),
            "too large to work out",
        ),
        ("calls", functions("fJ(x)+1", 5000), "nested too deeply"),
        ("parameters", chain, "nested too deeply"),
        (
            "parentheses",
            formula(format!("{}1{}", "(".repeat(100_000), ")".repeat(100_000))),
            "more than 200 levels deep",
        ),
        (
            "signs",
            formula(format!("{}1", "-".repeat(100_000))),
            "more than 200 levels deep",
        ),
        (
            "conditions",
            formula(format!("{}1", "1?1:".repeat(100_000))),
            "more than 200 levels deep",
        ),
        (
            "powers",
            formula(format!("1{}", "**1".repeat(100_000))),
            "more than 200 levels deep",
        ),
        (
            "a sum",
            formula(format!("1{}", "+1".repeat(100_000))),
            "more than 1000 operators",
        ),
        (
            "nested definitions",
            nested,
            "defined inside one another too deeply",
        ),
    ];
    for (what, text, says) in cases {
        let start = std::time::Instant::now();
        let e = std::thread::Builder::new()
            .stack_size(1 << 20)
            .spawn(move || {
                let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("no-harm");
                let models = open_bytes("a.lib", text.into(), &folder).unwrap();
                match &models[0].subcircuits {
                    Err(e) => e.clone(),
                    Ok(_) => simf_models::add(&models[0], "A", "a", &folder, false)
                        .unwrap_err()
                        .to_string(),
                }
            })
            .unwrap()
            .join()
            .unwrap();
        assert!(e.contains(says), "{what}: {}", &e[..e.len().min(300)]);
        println!("{what}: {:?}", start.elapsed());
    }
}

/// A file already in the models folder, included very many times.
#[test]
fn a_file_is_not_included_without_end() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("included");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("part.lib"), "* nothing\n".repeat(10)).unwrap();
    let including = |times: usize| {
        let text = ".include part.lib\n".repeat(times) + ".subckt A 1 2\nR1 1 2 1\n.ends\n";
        let models = open_bytes("a.lib", text.into(), &folder).unwrap();
        models[0].subcircuits.clone()
    };
    assert_eq!(including(100).unwrap().len(), 1);
    let e = including(20_000).unwrap_err();
    assert!(e.contains("includes too many files"), "{e}");
}

/// A model that is not refused can be run on the small stack of a program's main thread: its
/// formula is as deep as they may be.
#[test]
fn a_deep_formula_that_is_accepted_runs() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("deep");
    let _ = std::fs::remove_dir_all(&folder);
    let model = |nested: usize| {
        let sum = "+V(a)*1.5".repeat(90);
        let calls = format!("{}V(b){}", "g(".repeat(nested), ")".repeat(nested));
        format!(".func g(x) {{x{sum}}}\n.subckt A a b c\nB1 c 0 V={calls}\n.ends\n")
    };
    let add = |nested: usize| {
        let models = open_bytes("a.lib", model(nested).into(), &folder).unwrap();
        simf_models::add(&models[0], "A", "a", &folder, true)
    };
    let e = add(9).unwrap_err().to_string();
    assert!(e.contains("nested too deeply"), "{e}");
    add(7).unwrap();
    let run = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || {
            let options = simf_netlist::ParseOptions {
                libraries: vec![folder],
                ..Default::default()
            };
            let circuit = "t\nV1 a 0 1\nV2 b 0 2\nX1 a b c a\n.op\n";
            let netlist = simf_netlist::parse_with(circuit, Path::new("."), &options).unwrap();
            let copy = netlist.clone();
            drop(netlist);
            let done = simf_netlist::simulate(&copy).unwrap();
            done.runs[0].datasets[0].signal("V(c)").unwrap().values[0]
        })
        .unwrap()
        .join()
        .unwrap();
    // 2 + 7 * 90 * 1.5
    assert!((run - 947.0).abs() < 1e-6, "{run}");
}

/// Of several files with a known model's name, the version SimF was tested with is taken. With
/// the file in `library/third-party`, which the user downloaded.
#[test]
fn the_tested_version_is_taken_first() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library/third-party/UA741.301");
    let Ok(tested) = std::fs::read(path) else {
        eprintln!("skipped: UA741.301 is not in library/third-party");
        return;
    };
    let other = || file("old/UA741.301", MODEL);
    let right = || file("new/UA741.301", &tested);
    for files in [[other(), right()], [right(), other()]] {
        let models = open(zip(&files)).unwrap();
        assert_eq!(models.len(), 1);
        assert!(models[0].is_tested());
    }
}
