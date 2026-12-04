use std::{fs, io::Write as _, process::Command};

const BIN: &str = env!("CARGO_BIN_EXE_everything-to-reaper");

fn clip(time: f64, end: f64, loop_on: bool, loop_end: f64, markers: &str) -> String {
    format!(
        r#"<AudioClip Time="{time}"><CurrentStart Value="{time}"/><CurrentEnd Value="{end}"/>
<Loop><LoopStart Value="0"/><LoopEnd Value="{loop_end}"/><StartRelative Value="0"/><LoopOn Value="{loop_on}"/></Loop>
<Name Value="Beat"/><IsWarped Value="true"/><WarpMode Value="4"/><Fade Value="true"/>
<Fades><FadeInLength Value="1"/><FadeOutLength Value="0"/></Fades>
<SampleVolume Value="0.5"/><PitchCoarse Value="0"/><PitchFine Value="0"/><Disabled Value="false"/>
<SampleRef><FileRef><RelativePathType Value="3"/><RelativePath Value="Samples/Beat.wav"/><Path Value="/nowhere/Samples/Beat.wav"/></FileRef><DefaultSampleRate Value="48000"/></SampleRef>
<WarpMarkers>{markers}</WarpMarkers></AudioClip>"#
    )
}

fn mixer(extra: &str) -> String {
    format!(
        r#"<Mixer><Speaker><Manual Value="true"/></Speaker><Volume><Manual Value="1"/></Volume><Pan><Manual Value="0"/></Pan>{extra}</Mixer>"#
    )
}

fn convert(arrangement: &str, slots: &str) -> (String, String) {
    let master = mixer(
        r#"<Tempo><Manual Value="120"/><AutomationTarget Id="8"/></Tempo><TimeSignature><Manual Value="200"/></TimeSignature>"#,
    );
    let xml = format!(
        r#"<?xml version="1.0"?><Ableton MinorVersion="11.0_1" Creator="Ableton Live 11.0"><LiveSet><Tracks>
<GroupTrack Id="1"><Name><EffectiveName Value="Drums"/></Name><TrackGroupId Value="-1"/><DeviceChain>{m}</DeviceChain></GroupTrack>
<AudioTrack Id="2"><Name><EffectiveName Value="Loop"/></Name><TrackGroupId Value="1"/><DeviceChain>{m}
<MainSequencer><Sample><ArrangerAutomation><Events>{arrangement}</Events></ArrangerAutomation></Sample>
<ClipSlotList><ClipSlot><ClipSlot><Value>{slots}</Value></ClipSlot></ClipSlot></ClipSlotList></MainSequencer></DeviceChain></AudioTrack>
</Tracks><MainTrack><DeviceChain>{master}</DeviceChain></MainTrack>
<Scenes><Scene><Name Value="Intro"/></Scene></Scenes></LiveSet></Ableton>"#,
        m = mixer("")
    );
    let root = tempfile::tempdir().expect("temporary project directory");
    let input = root.path().join("Set.als");
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(xml.as_bytes()).expect("compress");
    fs::write(&input, gz.finish().expect("gzip")).expect("synthetic set");
    fs::create_dir(root.path().join("Samples")).expect("sample folder");
    fs::write(root.path().join("Samples/Beat.wav"), b"RIFF").expect("sample");
    let result = Command::new(BIN).arg(&input).output().expect("run binary");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    (
        fs::read_to_string(root.path().join("Set (from als).rpp")).expect("RPP"),
        String::from_utf8_lossy(&result.stdout).into_owned(),
    )
}

const STRAIGHT: &str =
    r#"<WarpMarker SecTime="0" BeatTime="0"/><WarpMarker SecTime="4" BeatTime="4"/>"#;

#[test]
fn loops_speed_fades_and_groups() {
    // The sample is at 60 BPM in a 120 BPM song: half speed of beats, double playrate.
    let (rpp, report) = convert(&clip(4.0, 14.0, true, 4.0, STRAIGHT), "");
    assert!(rpp.contains("TEMPO 120.000000 3 4"));
    assert!(rpp.contains("ISBUS 1 1") && rpp.contains("ISBUS 2 -1"));
    assert_eq!(rpp.matches("<ITEM").count(), 3);
    for position in ["2.0000000000", "4.0000000000", "6.0000000000"] {
        assert!(rpp.contains(&format!("POSITION {position}")), "{rpp}");
    }
    assert!(rpp.contains("LENGTH 1.0000000000"));
    assert!(rpp.contains("PLAYRATE 2.000000000000 1 0.000000"));
    assert!(rpp.contains("FADEIN 0 0.5000000000"));
    assert!(rpp.contains("FILE \"Samples/Beat.wav\""));
    assert!(report.contains("не найдено: 0"), "{report}");
}

#[test]
fn uneven_warp_uses_stretch_markers() {
    let markers = r#"<WarpMarker SecTime="0" BeatTime="0"/><WarpMarker SecTime="1" BeatTime="2"/><WarpMarker SecTime="3" BeatTime="4"/>"#;
    let (rpp, _) = convert(&clip(0.0, 4.0, false, 4.0, markers), "");
    assert!(
        rpp.contains(
            "SM 0.0000000000 0.0000000000 + 1.0000000000 1.0000000000 + 2.0000000000 3.0000000000"
        ),
        "{rpp}"
    );
}

#[test]
fn empty_arrangement_lays_out_session_scenes() {
    let (rpp, report) = convert("", &clip(0.0, 8.0, true, 8.0, STRAIGHT));
    assert!(rpp.contains("MARKER 1 0.000000000 \"Intro\" 0"), "{rpp}");
    // Eight beats rounded up to three bars of three.
    assert!(rpp.contains("LENGTH 4.0000000000"), "{rpp}");
    assert!(report.contains("сцены Session"));
}
