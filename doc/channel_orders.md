# Channel orders and active layouts

Each file has a **Channel order** choice in the Files sidebar. The diff pairing
window has independent choices for inputs A and B.

| Choice | Interpretation |
|---|---|
| Automatic | Uses a valid WAVEX speaker mask. A one-channel file without one takes its role from the file name (see below), or is Mono when the name has no role and the mask is absent or zero. Other files without a mask, or with a zero mask, assume Auro ID order. Invalid nonzero masks leave roles unassigned. |
| Auro ID order | Assigns roles using the numeric Auro channel IDs, overriding any WAVEX mask. |
| Unassigned | Keeps channel indices without assigning speaker roles. |

Automatic is the default. Its resolved source appears beneath the Files
selector and on hover over the diff input selector. The raw WAVEX mask remains
visible in file metadata even when another order is selected.

Track titles show the WAV index, short role, then path. The index and role occupy
fixed-width fields, so paths align across channels. The role field is blank for
unassigned channels, and a `*` marks expected padding. Long paths are shortened;
hover over the title to see the full path and file metadata.

## One-channel files

Sets of mono files, one per speaker, usually name the speaker at the end of the
file name: `Piece-22_2-96k-HLb.wav`. With Automatic, a one-channel file without a
WAVEX layout takes the role whose short name (as in track titles) equals the last
part of the file name after `-`, `_` or a space, ignoring case. `LFE1` is accepted
for LFE. The source then reads **File name**. Without such a suffix the file is
**Mono (assumed)** and plays on both sides. Choose Auro ID order or Unassigned to
override either.

## Ordinary WAV files in Auro ID order

This convention stores each channel at the WAV index equal to its numeric Auro
ID. Channels between active IDs can be silent padding. For example, a mono
center file stores three channels: index 0 is potentially L, index 1 R, and
index 2 C. The signal can be entirely in index 2.

Channel count alone does not establish an active layout. Expand **Metadata**
in the Files sidebar and choose **active layout** if you know which speakers
are active. Compatible named layouts are offered without selecting one
automatically. A three-channel file offers 1.0 and 3.0; selecting 1.0 marks
indices 0 and 1 as expected padding while keeping their potential roles visible.
Choose **Unknown** to clear the selection.

Candidates use the full WAV header count, including channels excluded from
loading. A candidate's highest numeric Auro ID plus one must equal that count.
Names with identical channel membership are grouped together. Additional
trailing padding and custom channel mappings are not supported yet.

Padding labels describe the selected layout; wavalyze does not scan for silence.
An ordinary WAV using another convention, such as a compact mono file with C at
index 0, needs a different interpretation. Until that order is supported, choose
Unassigned to avoid misleading roles. Unknown numeric IDs also remain unassigned.

## WAVEX and diff pairing

With Automatic and a valid WAVEX mask, the header supplies the roles and active
layout. Metadata shows that layout as a read-only value. The decoder follows the
Auro-3D Revision 2 convention, including its 22.x mapping; see the
[channel mapping details](../data/channel/README.md).

In the pairing matrix, rows are input A and columns are input B. Labels show
original WAV indices and short roles. Column labels use a compact font and can
be clipped; hover reveals full names. Unassigned roles are blank. Hovering a
checkbox identifies both channels and highlights its row and column labels.
A `*` on a heading indicates expected padding for an existing selected layout.
Active layout is chosen in Files, rather than in the pairing window.

Changing channel order or active layout updates labels and metadata. It preserves
audio samples, WAV indices, offsets, loaded channel selections, and checked diff
pairs; it does not pair channels by role automatically. Pairing-window choices
are applied to the compared files when you confirm.

## Starting a diff from Files

Drag an open file's header onto another header in the Files sidebar to open
channel pairing. The dragged file is A, the target is B, and the diff is A minus
B. This compares the currently loaded audio, including browser uploads; it does
not reread either file from disk. Only loaded channels are offered, using their
original WAV indices and full header metadata.

You can also drop one new WAV onto an open file's header. The new file loads
and becomes A; the existing file is B. Canceling pairing leaves the newly opened
file available. Dropping elsewhere retains the normal open behavior. Drops of
multiple files retain the existing open/two-file chooser behavior.
Drop targets span the padded header row across the sidebar. External file drags
reveal the available targets; the hovered row receives a stronger highlight when
pointer coordinates are available.

After confirming, the selected pairs appear as A channel, B channel, diff. A
source channel used in multiple pairs appears once. Source tracks for channels
not used by any selected pair are removed from the two files' track groups.
Their audio remains loaded and can be restored using **Load track** in Files.
Unrelated tracks and earlier diff tracks retain their relative order.

Existing source tracks keep their identities, visibility, height, selection, and
custom offsets. Dialog offsets update the compared files and tracks that inherit
file offsets; a track with its own offset keeps it. Previously closed channels
are restored only if selected for a pair. Source tracks and new diffs are grouped
at the first existing source track's position, or appended if no source tracks
remain open. Canceling or failing the comparison does not remove or reorder
existing tracks. Closing, reloading, or changing an input during computation
invalidates the result; reopen pairing to retry.

Native reload retains each file's choices and resolves them against the new
header. If an explicit active layout is no longer compatible, it is cleared.
Automatic can therefore resolve differently when the mask changes. These are
per-file choices for the current workspace; they are not global defaults saved
for future opens. Browser uploads support the same selectors but have no disk
reload source.
