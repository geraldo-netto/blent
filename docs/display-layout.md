# Tablet display layout (T2815)

The panel lets the user move the selected tablet's extended display
next to another monitor. Dragging edits a preview. Only **Apply** can move
a live display. The editor controls placement. Selecting a physical
monitor to mirror or changing display modes is outside the proposed edit.

## Editor component (T2816)

The planner (`common/src/display_layout.rs`) and GUI editor (`gui/src/display_layout.rs`)
accept a snapshot of 1–128 active outputs. Drag the highlighted tablet
to snap it to another display or use the anchor selector, edge buttons and
signed offset field. With the tablet focused, the arrow keys select an edge
and align the starting corners. **Cancel** clears the preview. Only **Apply
layout** returns a request to the caller. A changed snapshot invalidates
the draft. The editor makes no desktop API calls.

## Linux monitor placement (T2817)

The Linux backend (`host/src/output_layout.rs`) reads the current
RandR inventory on X11 and the KScreen JSON inventory on Wayland.
Other Wayland compositors need a working KScreen adapter. Unsupported
discovery fails explicitly. RandR transforms other than identity and
reflections currently require desktop settings. Rotation and KScreen
fractional scale are accounted for when computing logical bounds.

The backend matches a live tablet assignment to exactly one connected
EVDI card output and one active display by EDID. RandR provider names
can differ from kernel names. KScreen requires an unambiguous connected
DRM connector for the EDID lookup. Missing or duplicate identities
prevent automatic assignment. Repeated anchor IDs are session-only.

Apply acquires a per-user placement lock shared with automatic KScreen
placement. It rechecks ownership, inventory and requested bounds before
issuing one position-only command for changed outputs. It verifies
the entire active layout afterward. A rejected or partial change can be
reversed only when the original assignment is still live, every display
matches its previous or requested state, and a second read confirms no
intervening change. Otherwise inspect desktop settings before retrying.
Changes initiated by other desktop applications cannot be locked out.

The native X11 check used a private Xvfb screen. Scripted KScreen and
synthetic multi-output tests covered discovery, scaling, command arguments,
stale edits and rollback. Physical multi-output validation remains T2823.

## Settings and reconnect (T2818)

The GUI sends a layout request through the existing display control channel.
The daemon checks its owner identifier, tablet identity and original slot
lease. A capture registration binds that slot to a route generation, live
card publication and continuing display request. A replaced route, withdrawn
card, stopped session or old snapshot invalidates the edit. Native layout
jobs drain during shutdown even if the GUI disconnects.

The daemon saves an anchor identity, edge and signed offset only after
a verified manual Apply. A session-only anchor clears any old preference.
Each newly registered display generation gets one automatic restore attempt.
The planner resolves the anchor against fresh outputs and skips an identical
position. An invalid saved placement leaves the current layout in place and
logs a warning. ADB serials and direct USB peers are distinct identities.
The X11 input watcher follows RandR changes independently. Input mapping
retries against the current RandR inventory without probing connectors.

Tests cover private GUI and daemon sockets, stale or replaced sessions,
unavailable desktops, isolated persistence, changed output keys, identical
positions and a simulated reconnect. Live monitor and touch acceptance
remain under T2823. Windows placement is unavailable.

On Dec 22, 2026, a physical Cinnamon X11 test of **Pause display** and
**Resume display** kept the same EVDI helper and display lease. The DRM
and RandR trace showed no output or geometry changes during the short
pause and resume, and tablet render acknowledgements resumed. Before
the change, a full **Stop display & input** detached EVDI and the desktop
temporarily disabled the physical HDMI scanout while resizing. That was
the source of the reported blank during Stop.

## Starting point before T2816

- Display settings (`gui/src/display_settings.rs`) offers the four
  directions in Position (`common/src/model.rs`). There is no anchor
  monitor or offset in this choice.
- DisplayAdapter (`host/src/display_desktop.rs`) can read a text listing
  on X11. Its structured inventory and automatic placement use KScreen
  on Wayland. KScreen placement (`host/src/kscreen.rs`) positions the
  tablet against the bounding box of the other screens and can translate
  the whole arrangement to a nonnegative origin.
- Input mapping (`common/src/input_mapping.rs`) already provides rotation,
  validated physical pixel rectangles and snapshot checks. The layout editor
  needs separate logical coordinates because a compositor can scale outputs
  differently. Input continues to use its own verified physical geometry.

## Shared contract

Put the model and planning functions in the common crate. Let the host own
a display backend, serialize changes per desktop and publish typed results to
the GUI. No platform types, commands or library objects cross this boundary.

| Value | Meaning |
| --- | --- |
| Capabilities | Explicit observation, positioning and recovery support with a reason when unavailable. A read-only adapter can still draw the layout. |
| Snapshot | Opaque revision and bounded list of outputs. Refresh the revision on topology, ownership, geometry, mode, scale, rotation, mirroring or primary changes. |
| Output | Snapshot-local key, optional stable anchor identity, label, active state, primary flag, optional mirror group, logical bounds, physical mode size, positive rational scale and rotation. |
| Assignment | Selected tablet identity, live session generation and exactly one owned output key. The host resolves and verifies ownership independently of the GUI. |
| Placement | Anchor key, edge and signed offset along that edge. Use the existing four directions. Persist the verified tablet identity, stable anchor identity, edge and offset only after success. |
| Request | Expected revision, assignment and placement. Never accept a caller-supplied list of physical display changes. |
| Result | Verified snapshot, unchanged, stale, unsupported, invalid, restored after failure or recovery required. Include the observed state when available. |

Use signed, checked 64-bit logical coordinates and half-open rectangles with
positive extents. The adapter supplies the effective desktop rectangles after
rotation and scaling. Never rotate or divide these again. Keep negative
origins. An adapter with integral positioning can quantize once during
planning and return the exact representable preview for validation.

Use tablet identities (`common/src/tablets.rs`) to distinguish ADB and
paired USB assignments. Instance numbers, connector names, display numbers
and labels alone cannot prove ownership. If a durable anchor is unavailable
or ambiguous, offer session-only placement. Never guess on reconnect.

## Editing and applying

1. Fit the union of active logical rectangles into the panel using one
   scale and translation. Freeze that transform during a drag. Number the
   screens, label the selected tablet and group mirrored outputs visually.
   A mirrored or unowned tablet is read-only.
2. Drag the tablet or use keyboard controls to choose an anchor, edge and
   offset. Snap to the closest valid edge and offer alignment at either end
   or the centre. Require positive shared edge length and reject overlap,
   overflow and unsupported extents. Preserve the relative geometry of
   every other screen. Cancel discards the draft.
3. For example, a 1280×800 tablet at the left of a 3840×2160 primary at
   (0, 0), bottom aligned, starts at (−1280, 1360). An adapter requiring
   nonnegative coordinates can translate both by (1280, 0). The equivalent
   desktop then has the tablet at (0, 1360) and primary at (1280, 0).
4. On Apply, re-read the desktop and verify the revision, assignment and
   ownership. Reject stale edits and refresh the panel. Compare positions
   relative to the anchor so an origin change alone never triggers a
   modeset. Submit a single validated change where supported. Preserve
   modes, scale, rotation and the primary selection.
5. Read back the result. Verify the tablet position and all unaffected
   displays before persisting. Refresh input mapping from the actual
   connector and final geometry. If verification fails, restore the previous
   arrangement only when the same output identities and change ownership
   remain provable. Otherwise report recovery required and show the current
   state. A timeout alone cannot release an outstanding operation.
6. On reconnect, resolve the saved anchor and current tablet afresh. Recheck
   the plan against current bounds and skip an equivalent placement. Show
   unresolved preferences for review when an anchor disappears or the
   requested arrangement no longer fits.

## Delivery and verification

- **T2816** exercises the planner and panel with fake backends. Cover
  negative origins, fractional scaling, rotation, mirror groups, duplicate
  identities, bounded invalid inputs, stale drafts and keyboard parity.
  Assert zero native writes during drag, cancel and unchanged Apply.
- **T2817** implements native inventory and apply separately. For Linux,
  evaluate RandR and KScreen independently by capability. Keep origin
  normalization and command construction in the adapter. A future Windows
  adapter can preserve signed origins and map its own display identities
  without changing the planner. Windows work remains paused.
- **T2818** verifies end-to-end settings, recovery, concurrent changes,
  unplug, reconnect and T2810 input routing on each supported backend.
  Record physical output stability and visible interruptions separately.
  Successful model tests alone do not establish native placement support.
