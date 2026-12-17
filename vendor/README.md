# Vendored crates

The WebRTC that calls use (`crates/ttuyrmsh-call`), as rusty-teams patched
it (https://github.com/danieldaeschle/rusty-teams, commit 70533cc,
`vendor/`): LiveKit's `webrtc-sys 0.3.48`, `webrtc-sys-build 0.3.19` and
`libwebrtc 0.3.51` (Apache-2.0, see each crate's `NOTICE.md`), with the
changes listed in `webrtc-sys/PATCH.md` and `webrtc-sys-build/PATCH.md`
(MIT, rusty-teams). The one that matters most for us: the audio device is
set up again for each call, so a second call in the same process has a
microphone and sound.

Building them downloads Google's prebuilt libwebrtc and, on Linux, needs
clang (`clang++`, or `CXX` pointing at one): libwebrtc is built against
Chromium's libc++, which GCC miscompiles calls into.
