# Playback

Wavalyze plays the open files through the system's audio output, natively and in the browser
(see [In the browser](#in-the-browser)). All open files play together, mixed down to the device's outputs:
stereo, or any speaker layout once the outputs are labelled (see [Downmix](#downmix)). Playback never
changes what is drawn: the waveforms always show the original samples, also when a file is
resampled for the output.

## Transport

The transport bar sits above the tool bar.

| Control | Key | Action |
|---|---|---|
| ⏵ / ⏸ | Space | Play / pause |
| 🔁 | L | Loop on/off: repeat the loop region, or everything when there is none |
| ⬌ | Shift + L | Set the loop region to the selection |
| 🗙 | Esc | Clear the loop region (only while there is one) |
| Mono | Alt + M | Play every track as mono, see [Play as mono](#play-as-mono) |
| Off \| A \| B | B, Shift + B | A/B comparison, see [A/B](#ab). B switches it on at A, or to the other side; Shift + B switches it off |
| ← / → | ← →, Shift + ← → | Seek back / forward, see [Seek](#seek) |
| 🔊 | | Master gain on all outputs. Drag or scroll (1 dB a notch, Shift: 0.1 dB), double-click to type a value, right-click for 0 dB |
| CLIP | | Lights when the output goes past full scale and shows by how much. Click to reset |

Settings > Shortcuts lists all keys. They cannot be changed yet.

The bar also shows the time of the playhead while playing, and of the play cursor otherwise.
When the output stops by itself (for example, the device disappeared), playback stops and the bar
shows why. Wavalyze never moves playback to another device on its own. Press play to try again.

### Where play starts

- **Play cursor.** A click on a waveform sets the play cursor: where the next play starts (a
  click before 0 sets it to 0). A selection moves the play cursor to its start, but only while
  stopped or paused.
- **Pause.** By default, pausing puts the play cursor back where play started, so play, pause,
  play repeats the same part. With Settings > Playback > Pause "Moves the play cursor", play
  resumes where it paused.
- **Click while playing.** By default, a click while playing only sets the play cursor and
  playback goes on. With Settings > Playback > Click while playing "Jumps there", playback jumps
  to the click.
- **Selection.** With loop off, play starts at the play cursor. When the cursor is inside the
  selection, playback stops at the selection's end. Turn this off with Settings > Playback >
  Selection "Stop at its end".
- **Loop.** With loop on, a play cursor outside the loop region moves to the region's start.
  The loop region is drawn in the overview and the tracks. The region is set when play starts,
  but loop can be switched on and off while playing.
- A play cursor past the end of all files starts from 0.

### Seek

← and → move the play cursor back and forward; while playing, playback jumps there. Shift + ← →
use a second step. Settings > Playback > Seek step and Other seek step set them, each in percent
of the length of all files, in seconds or in samples (at the rate most visible tracks have).
Defaults: 1 s, and 10 % with Shift. Seeking stops at 0 and at the end of all files.

### Play at start

With Settings > General > Opening files > "Play the files", the files given on the command line
play once loaded, when they form one group: one file, or one [bed](#groups) of mono files. This
also holds for files sent to a running wavalyze, see [the command line](cli_args.md).

With Settings > Playback > View "Follow playhead" (on by default), the view pages along when the
playhead leaves it.

## What plays

Every visible track of every open file plays, each at its position on the timeline (file offsets
included). Diff tracks play too. Channels marked as padding are left out. Which of them are heard
depends on [mute and solo](#mute-solo-and-play-as-mono) and [A/B](#ab); each track's
[trim](#trim) sets its level.

The output opens at the sample rate of the last clicked track's file. Settings > Playback >
Sample rate can fix it to one rate instead. Files at other rates, or all files when the device
cannot run at the wanted rate, are resampled for playback only.

Short fades at start, stop, seek and loop points avoid clicks. Settings > Playback > Fade sets
their length (default 5 ms; 0 switches instantly and clicks).

## Mute, solo and play as mono

Every track has three toggles at the top of its sidebar: ◎ (play as mono), M (mute) and S (solo).
Every file row in the Files tab and every group in the [Groups tab](#groups) has the same three.
They act on all tracks of that file or group. A button filled with its colour is on; an outlined
button is on for only some of the tracks.

### Who is heard

- Hidden tracks are never heard, and their solo does not count.
- With [A/B](#ab) on, only the tracks on the chosen side can be heard, and only their solos count.
  The rules below apply among those tracks.
- When any visible track is soloed, only the soloed tracks are heard, also when they are muted:
  solo wins over mute.
- Otherwise every track that is not muted is heard.

Tracks that are not heard are drawn dimmed. Mute and solo are not saved; they start off for every
file.

### Clicks

◎, M and S all work the same way:

| Input | On a track | On a file row or group |
|---|---|---|
| Click | Toggle this track | Toggle all its tracks |
| Shift + click | Toggle all tracks of its group | Same as click |
| Ctrl + click | Only this track: off on all other tracks. Again: off | Only its tracks |
| Ctrl + Shift + click | Only the tracks of its group | Same as Ctrl + click |

A toggle on several tracks sets them all to the opposite of the clicked track's state (for a file
row or group: off when all are on, otherwise on).

### Keys

| Key | Action |
|---|---|
| M | Mute the selected tracks, or the last clicked track when none is selected |
| Shift + S | Solo the selected tracks, or the last clicked track |
| Alt + S | Clear all solos |
| Alt + M | Play all tracks as mono (the transport Mono button) |

M and Shift + S switch the flag on for all the tracks when any of them has it off, otherwise off
for all.

### Play as mono

A track with ◎ on plays at 0 dB on L and R (or on C, see below), whatever its channel role. LFE
tracks are heard too. The transport's Mono button does this for all tracks, on top of the
per-track switches; it is saved in the settings, the per-track switches are not. Switching while
playing crossfades.

## Groups

The Groups tab in the left panel lists the tracks by group:

- **One group per file**, named after the file.
- **A bed:** mono files opened together (in one file dialog choice, one drop or on the command
  line) form one group when their names differ only in the channel role at the end, for example
  `Song-L.wav`, `Song-R.wav` and `Song-C.wav`. They also need the same sample rate, and no role
  may appear twice. The group is named after the shared part (`Song`); its hover lists the files.
  The Files tab still lists each file.
- **Other** holds the tracks of no file, such as diff tracks.

Each group row has the A/B tag and ◎ M S for all its tracks. Open the row to see its tracks and
set the [trim](#trim) of the group or of each track. Shift + click on a track's ◎ M S or A/B tag
acts on its whole group.

## A/B

A/B compares two sets of tracks, for example two versions of a mix. Every track is on side A, on
side B or on neither, shown by the tag next to its ◎ M S (– for neither). Click the tag to cycle
– → A → B → –; on a group or file row it sets all their tracks.

The transport's Off | A | B switch (keys: B to switch on or to the other side, Shift + B for off)
chooses what is heard:

- **Off:** A/B has no effect, and the tags are drawn faintly.
- **A or B:** only the tracks on that side can be heard. Mute, solo and mono keep working for
  them; the other tracks keep their buttons but are silent.

When A/B is switched on and no track is on a side yet, the first group goes on A and the second
on B. Switching sides while playing crossfades. The sides are not saved.

## Trim

Every track has a trim for playback, from -inf (shown at -60 dB) to +12 dB, for example to match
levels before an A/B comparison. Set it in the Groups tab per track or per group, or in a file row
of the Files tab for all tracks of the file. When the tracks differ, the group or file shows
"mixed", and a change sets them all to one value. Drag or scroll (1 dB a notch, Shift: 0.1 dB),
double-click to type a value, right-click for 0 dB. Changes ramp over the fade length. The trim is not saved, and it does not change what is
drawn.

## Downmix

Each track's channel role decides where it plays (see [channel orders](channel_orders.md) for
how roles are found). The downmix plays on the device's outputs, by their
[labels](#output-labels-and-test-signal): a role that an output has plays there at 0 dB, and any
other role folds onto the outputs nearest to it.

Tracks without a role: two such tracks of one file play as L and R; any other track without a
role plays as Mono.

The hover on a track's header shows its Downmix: the role it plays as, and its gain on each
output. While no output is open, it shows the outputs the next play opens.

There is no limiter. Use the master gain when CLIP lights.

### Default rules

A role the outputs lack folds step by step, layer by layer: first the bottom layer, then the top,
the heights, the backs and surrounds, and last the front. Each step moves a role to roles closer
to the outputs, and stops at a role the outputs have. Gains multiply along the steps; when
several paths end on one output, their gains add up.

- **Bottom:** folds up to the middle layer at 0 dB (BL to L, BLs to Ls, BC to C), or to the
  bottom fronts when the outputs have those.
- **Top:** TL and TR go to T, else to the heights or the middle layer, split at -3 dB. T splits at
  -3 or -6 dB over the nearest four (or two) outputs.
- **Heights:** fold down to the middle layer at 0 dB (HL to L, HLs to Ls, HC to C); with front
  heights but no surrounds, backs or Cs, the rear heights go to the front heights instead. HLb
  goes to HLs when the outputs have those. HC splits over HL and HR at -3 dB when the outputs
  have them.
- **Backs and surrounds:** Lb goes to Ls at 0 dB, Ls to L at -3 dB. Cs splits over the backs (or
  surrounds) at -3 dB, else over L and R at -6 dB.
- **Front:** Lw goes to L at 0 dB. LC splits over L and C at -3 dB each, or goes to L at 0 dB
  without C. C splits over L and R at -3 dB.
- **LFE:** plays on an LFE output (LFE2 there too). Without one, see the LFE setting below.
- **Mono:** plays on an M output. Without one, see the Mono setting below.

The same applies to the right side. Some results:

| Role | Stereo | 5.1 | 7.1.4 |
|---|---|---|---|
| C | L, R -3 dB | C | C |
| LFE, LFE2 | L, R -3 dB | LFE | LFE |
| Ls | L -3 dB | Ls | Ls |
| Lb | L -3 dB | Ls | Lb |
| Cs | L, R -6 dB | Ls, Rs -3 dB | Lb, Rb -3 dB |
| LC | L | L, C -3 dB | L, C -3 dB |
| HL | L | L | HL |
| HLs | L -3 dB | Ls | HLs |
| HC | L, R -3 dB | C | HL, HR -3 dB |
| T | L, R -3 dB | L, R, Ls, Rs -6 dB | HL, HR, HLs, HRs -6 dB |
| BLs | L -3 dB | Ls | Ls |

Settings > Playback:
- **Mono plays on.** "L and R" (default) or "C when the output has one".
- **LFE in the downmix.** "-3 dB to L and R" (default) or "Left out", when the outputs have no
  LFE.

### Downmix matrix

The Downmix window (View > Downmix matrix…, or the button in Settings > Playback and in its
Outputs section) shows the downmix for the current output layout: input roles in the rows,
output roles in the columns, gains in dB. It shows the roles of the open tracks and M; "Show all
roles" shows every role.

- Dimmed cells are the defaults; bright cells are your changes. · means not connected.
- Drag or scroll a cell (Shift: finer), or click it to type a gain in dB. Down to -60 dB, or
  typing "off", disconnects it. A change applies when the drag ends, or shortly after scrolling
  or typing.
- Right-click a cell to reset it, disconnect it or set it to 0 dB. "Reset all…" resets the whole
  layout. A cell set back to its default value counts as reset.

Changes are saved per output layout (the output roles, for example `L R C LFE Ls Rs`), so they
come back whenever the outputs have that layout, on any device. Only the changes are saved; the
defaults follow the rules above. While playing, a change crossfades over the fade length.

## Audio output settings

Settings > Playback, below the playback settings. The output is opened when you first play;
"List audio devices" probes the system earlier, so you can choose a device.

- **Host, device.** The system default unless chosen. Refresh lists the devices again, for
  example after plugging one in.
- **Sample rate.** "Follow the file", or a fixed rate the device supports.
- **Channels.** 2 (stereo) by default, up to the number the device offers. Choose the count of
  your speaker setup, for example 6 for 5.1, to play more than stereo.
- **Buffer.** Default about 21 ms, which avoids underruns with ALSA through PipeWire. The
  section shows the open stream and its dropouts; a larger buffer usually helps against crackles.

Changes are saved. When playing, playback goes on from the same position on the new output.

### Output labels and test signal

Outputs lists the device's output channels with a speaker role each, saved per device. Without
your own labels, outputs follow the host's usual order: stereo L R, 6 channels 5.1, 8 channels
7.1, and other counts L and R on the first two, the rest unlabelled. A role can be on one output
only; choosing it for another output takes it away from the first. "Reset to default" returns to
the usual order.

| Channels | Most hosts (WAV order) | ALSA and JACK |
|---|---|---|
| 6 | L R C LFE Ls Rs | L R Ls Rs C LFE |
| 8 | L R C LFE Lb Rb Ls Rs | L R Lb Rb C LFE Ls Rs |

The downmix plays on all labelled outputs; unlabelled outputs stay silent. When no outputs are
labelled L and R, it plays stereo on outputs 1 and 2 and says so.

On Linux, the `pipewire` and `default` devices offer up to 64 channels: PipeWire takes any
count. By default it connects the stream to the default output and converts it to that output's
layout itself, by speaker position, after wavalyze's downmix. To route each output elsewhere (a
multichannel interface, several devices, a recorder or a meter), connect the ports by hand, for
example with `qpwgraph` or `pw-link`, and label the outputs to match.

⏵ next to an output plays pink noise on that output only (-20 dBFS RMS, before the master gain).
Use it to check which speaker an output feeds. ⏹ stops it.

The playhead shows what the device plays now: it allows for the output's latency, as the device
reports it, so at the start it waits until the sound starts.

## In the browser

The web build plays through an AudioWorklet: the audio runs on the browser's audio thread, so
drawing and loading do not interrupt it. It needs the page to be cross-origin isolated, which
the web build already needs for its worker threads.

- The browser has one output: there is no host or device to choose. Channels go up to what the
  browser reports for the output, usually 2.
- The buffer is the browser's: 128 frames in Firefox.
- Settings are not saved in the browser (see the [README](../README.md#browser-settings)), so
  output labels and downmix changes last until the page reloads.
- Browsers start audio only after you have interacted with the page. Tested in Firefox. Chrome
  should work the same way; Safari may stay silent, as it is stricter about where audio may
  start.
