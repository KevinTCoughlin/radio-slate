# Audio fixtures

Pink noise with raised treble, two seconds long (half a second for FLAC), at
44,100 Hz in stereo. The right channel is a quarter as loud as the left. It
was generated for these tests, so there is nothing to license.

Noise, because HE-AAC v1 rebuilds everything above about 11 kHz from a small
side channel (SBR), and v2 also rebuilds the second channel (parametric
stereo). A decoder without them plays the rest and reports no error. The
tests in [`audio_formats.rs`](../../audio_formats.rs) look for the treble and
for both channels.

FFmpeg made every file but the three `.aac` ones, which come from the
Fraunhofer FDK AAC encoder: LC at 96 kbit/s, v1 at 48 and v2 at 32. The HLS
playlists hold the same LC and v1 audio in MPEG-TS segments.
