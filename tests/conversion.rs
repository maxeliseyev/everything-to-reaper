use std::{fs, path::Path, process::Command};

const BIN: &str = env!("CARGO_BIN_EXE_everything-to-reaper");

fn compare(source_dir: &str, fixture: &str, input_name: &str) {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(source_dir);
    let scratch = tempfile::tempdir().expect("temporary project directory");
    let root = scratch.path();
    let input = root.join(input_name);
    fs::copy(fixtures.join(fixture), &input).expect("copy synthetic source");
    let (folder, audio) = if source_dir == "pt" {
        ("Audio Files", "Stereo.wav")
    } else {
        ("Audio", "Clip.wav")
    };
    fs::create_dir(root.join(folder)).expect("create audio folder");
    fs::copy(
        fixtures.join(folder).join(audio),
        root.join(folder).join(audio),
    )
    .expect("copy media");

    let output = root.join(format!("{fixture}.expected.rpp"));
    let result = Command::new(BIN)
        .arg(&input)
        .arg("-o")
        .arg(&output)
        .output()
        .expect("run binary");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let normalize =
        |text: String| text.replace(root.to_str().expect("Unicode fixture path"), "$FIXTURE");
    assert_eq!(
        normalize(fs::read_to_string(&output).expect("generated RPP")),
        fs::read_to_string(fixtures.join(output.file_name().expect("output filename")))
            .expect("Python RPP")
    );
    let report = format!("{fixture}.expected - report.txt");
    let expected = fs::read_to_string(fixtures.join(&report))
        .expect("Python report")
        .replace(fixture, input_name)
        .replace(
            &format!("{input_name}.expected.rpp"),
            &format!("{fixture}.expected.rpp"),
        );
    assert_eq!(
        normalize(fs::read_to_string(root.join(report)).expect("generated report")),
        expected
    );
}

#[test]
fn protools_ptx() {
    compare("pt", "Session.ptx", "Session.ptx");
}
#[test]
fn protools_ptf() {
    compare("pt", "Session.ptf", "Session.ptf");
}
#[test]
fn cubase_cpr() {
    compare("stein", "Project.CPR", "Project.CPR");
}
#[test]
fn nuendo_npr() {
    compare("stein", "Project.CPR", "Project.npr");
}

#[test]
fn no_overwrite_reuses_existing_rpp() {
    let root = tempfile::tempdir().expect("temporary project directory");
    let input = root.path().join("Edited.PTX");
    let output = root.path().join("Edited (from ptx).rpp");
    fs::write(&output, "existing project").expect("existing project");
    let result = Command::new(BIN)
        .arg(&input)
        .arg("--no-overwrite")
        .output()
        .expect("run binary");
    assert!(result.status.success());
    assert_eq!(
        fs::read_to_string(output).expect("unchanged RPP"),
        "existing project"
    );
}

#[test]
fn reaper_request_accepts_unicode_paths_as_data() {
    let tmp = tempfile::tempdir().expect("temporary project directory");
    let input = tmp.path().join("Сессия с пробелами и $знаками.PTX");
    let output = tmp.path().join("Импорт с пробелами.rpp");
    let request = tmp.path().join("request");
    fs::copy("tests/fixtures/pt/Session.ptx", &input).expect("synthetic session");
    fs::write(
        &request,
        format!("{}\0{}", input.display(), output.display()),
    )
    .expect("REAPER request");
    let result = Command::new(BIN)
        .arg("--reaper-request")
        .arg(request)
        .output()
        .expect("run binary");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
    assert!(output.is_file());
    assert!(tmp.path().join("Импорт с пробелами - report.txt").is_file());
}

#[test]
fn invalid_or_unsupported_project_does_not_write_outputs() {
    let root = tempfile::tempdir().expect("temporary project directory");
    let output = root.path().join("Broken.rpp");
    for ext in ["ptx", "cpr", "txt"] {
        let input = root.path().join("Broken").with_extension(ext);
        fs::write(&input, b"invalid project").expect("invalid source");
        let result = Command::new(BIN)
            .arg(&input)
            .arg("-o")
            .arg(&output)
            .output()
            .expect("run binary");
        assert!(!result.status.success(), "invalid {ext} accepted");
        assert!(!String::from_utf8_lossy(&result.stderr).contains("panicked"));
        assert!(!output.exists());
        assert!(!root.path().join("Broken - report.txt").exists());
        assert_eq!(
            fs::read(input).expect("unchanged input"),
            b"invalid project"
        );
    }
}
