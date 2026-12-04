# Porting notes

## Mapping

| Python source | Rust / Lua |
| --- | --- |
| `ptfile.py`: `unscramble`, `Block`, `Session` | `protools/model/file.rs`: `Session::read`, flat block arena |
| `ptsession.py`: `Model`, playlist data, tempo, markers | `protools/model.rs` and `protools/model/file/decode.rs` |
| `Model.render`, `_apply`, `window`, `resolve_overlaps` | `protools/model/timeline.rs` |
| `protools2rpp.py`: `Converter`, audio lookup / channels, report | `protools.rs`, `media.rs` |
| `stein_format.py`: `load`, `Node` | `steinberg/file.rs`: `Tree::read`, flat node arena |
| `steinberg2rpp.py`: track tree, channel, units, tempo, markers | `steinberg.rs` |
| `Project.audio_file`, clip info, audio events, fades, overlap | `steinberg/audio.rs` |
| `Project.midi_part`, MIDI source | `steinberg/midi.rs`, `rpp.rs` |
| Both `write_rpp` functions, reports and entry points | `rpp.rs`, `report.rs`, `main.rs`, format-specific reports |
| Both REAPER actions | `reaper/Import project to REAPER.lua` |

## Parity and scope

- Neither upstream repo contains a test suite or redistributable projects. `tests/fixtures/` contains synthetic source files and golden text emitted by Python (Pro Tools `53f104d`, Steinberg `0fe1634`). Golden tests compare the complete RPP and report after replacing the temporary directory prefix. The Nuendo extension test reuses the Steinberg container fixture.
- Fixtures cover both Pro Tools XOR schemes and byte orders, stereo sides, clip groups, crossfades, missing media, tempo changes and markers; and Steinberg folders, track/part time bases, edited pieces, overlap, muted parts, MIDI, fixed tempo and meters.
- The Lua action is exercised with a mocked REAPER API; no interactive REAPER playback or real project import has been verified here.
- Source positions in Pro Tools remain integer samples until serialization. Assumptions about flags, fades, fixed tempo in Steinberg and unavailable features are preserved.
- Differences: the CLI requires an `.rpp` output extension. Bounds checks reject malformed input with contextual errors. A truncated Steinberg MIDI event becomes a warning. File search is deterministically sorted, so ties between duplicate media basenames may resolve differently. The `.rpp` and report are staged and written by separate atomic replacements.
- The original `verify_timing.py` diagnostic utilities and standalone Python icon generator are not part of the unified import action and have not been ported.

## Verification

`cargo build --release --locked`, `cargo test --locked`, `cargo clippy --locked --all-targets --all-features -- -D warnings`, `lua tests/reaper_action.lua`.
