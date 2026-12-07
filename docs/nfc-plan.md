# NFC tag reading scope and implementation plan

The Linux desktop app can request one NFC tag read from the selected tablet and
copy the result to the clipboard. Use matching desktop and Android builds. ADB
and paired direct USB with `accessory-transport` have hosted transport and
lifecycle coverage. Physical NFC and direct-USB acceptance is tracked in T1665.

```mermaid
flowchart LR
    Click[Computer: Read NFC tag] --> Invite[Invited connection to the selected tablet]
    Invite --> Reader[Tablet foreground reader]
    Tag[NFC tag] --> Reader
    Reader --> Bounds[One bounded outcome]
    Bounds --> Clipboard[Computer clipboard]
```

NDEF is the standard format for records stored on tags. Blent delivers records;
it never opens links, runs their contents or writes to tags. NFC hardware can
write tags, but this feature is read-only.

## Owner decisions (December 3)

- NFC is a one-shot read, not a continuous stream. Each read uses its own
  invited connection, like camera and audio, so it does not need an active
  display session.
- The connection has its own size limit, separate from the display input socket.
- A completed read is copied to the operating system clipboard.
- The desktop GUI is the only interface in this batch. CLI JSON output is
  deferred (T2021).

## Read contract

The contract lives in `common/src/nfc.rs` and `common/src/nfc/wire.rs`. The
Android producer mirrors it in `android/app/src/main/java/com/blent/NfcWire.kt`.
Both sides test against the shared vectors in `testdata/nfc-v1.json`.

1. The tablet connects to the invited port and sends a 72-byte greeting:
   `BLNFC001` followed by the invitation's 64-character credential.
2. It sends exactly one outcome frame: a status byte and a big-endian 32-bit
   body length.
3. After validating the complete frame, the host replies with one
   acknowledgement byte (`1`).

Only the `read` status carries a body. Every other status has an empty body.
Those statuses are `unsupported`, `disabled`, `unauthorized`, `timed_out`,
`tag_lost`, `not_ndef`, `empty`, `malformed`, `too_large` and `cancelled`. A tablet
without NFC, with NFC switched off, or without sharing authorization therefore
cannot deliver tag data.

A read body contains:

- The tag identifier, 0–16 bytes.
- A technology bit set in the order NfcA, NfcB, NfcF, NfcV, IsoDep,
  MifareClassic, MifareUltralight, Ndef, NdefFormatable, NfcBarcode. Ndef is
  required. Unknown bits are rejected.
- 1–64 records, each carrying its type name format, type, identifier and payload.

Bounds:

- A message may hold at most 65,536 bytes of record type, identifier and payload
  combined.
- The type name format must be 0–5. Formats reserved for chunked raw tag
  memory are rejected.
- Empty records have no content. Unknown records have no type. Every other
  record needs a type.
- The host checks each length before it allocates memory. A frame that is
  truncated, has trailing bytes, has the wrong length or exceeds a bound is
  rejected as a whole.

Android's serialization normalizes records, so a read is record delivery, not a
byte-identical dump of tag memory. Android protected or payment credentials are
not general tag-reading capabilities.

The direct-USB management contract reserves resource `5` (capability bit `0x10`)
and mux channel `7`. The offer body contains the 32 credential bytes followed
by the two-byte big-endian tag wait in seconds (5–120). Commit, channel credit,
revoke and settlement use the existing exact resource lease. After the host's
acknowledgement, the tablet echoes byte `1` on this channel and holds its socket
until the host retires the route. The host checks the echo before releasing the
channel, so a write into the local broker socket alone cannot complete the
exchange. ADB uses the original one-way acknowledgement.

## Host session

The Linux host session lives in `host/src/nfc.rs` and its controller in
`host/src/nfc_control.rs`. Each Start runs exactly one attempt for the
explicitly selected tablet:

1. Validate the 5–120-second wait (default 30) and require one selected tablet.
2. Listen on a fresh loopback port with a fresh 64-character credential.
3. For ADB, own a temporary reverse mapping and send
   `am broadcast -n io.github.geraldo_netto.blent/com.blent.NfcReceiver --es token … --ei port … --ei wait_seconds …`.
   The tablet must acknowledge it with exactly one `result=1` broadcast reply.
   For paired direct USB, register the listener and offer the NFC resource over
   the authenticated link. No display session is needed.
4. Allow the requested wait plus 30 seconds for the invitation and exchange.
5. Close the original reverse mapping or USB registration and wait for its
   actual cleanup before returning.

Connection handling:

- ADB connections have 2 seconds to send a matching greeting. The direct-USB
  broker can connect the host's local socket before the tablet has an outcome.
  The USB greeting may begin within the whole attempt deadline and has up to
  2 seconds to finish. A bad greeting closes that socket without an answer.
- The first authenticated connection decides the attempt. Its outcome and any
  required receipt must finish within 5 seconds and the overall attempt deadline.
  An invalid outcome gets no acknowledgement.
- Stop ends a pending attempt without an outcome.
- A second Start is rejected until the current attempt ends.
- A finished attempt publishes its outcome once, with an increasing completion
  number. Status text never includes tag contents.

## Tablet reader

The Android reader lives in `NfcReceiver.kt`, `NfcReadOwner.kt`,
`AndroidNfcReader.kt` and `NfcControls.kt`. It handles one host request at a
time:

1. `NfcReceiver` accepts the ADB invitation through a broadcast protected by the
   `DUMP` permission. Paired direct USB publishes the NFC route from the private
   connection worker to the app process only after authenticated admission.
   Its loopback listener uses the original NFC resource lease. Invitations
   carry one credential, one valid port and a 5–120-second wait.
2. A new invitation replaces an unfinished tablet read. A replaced or withdrawn
   invitation cannot start the reader or publish its result. A new registration
   waits for the original reader's disable operation to return.
3. The request waits for a resumed Blent screen. With the screen open, the
   tablet answers at once with `unsupported` (no NFC adapter) or `disabled`
   (NFC switched off).
4. Sharing needs the setting **Allow the computer to request NFC tag reads**.
   Without it the tablet asks once. Allow remembers the choice and continues.
   Decline or clearing sharing while a read waits answers `unauthorized`.
5. Reader mode is enabled for NFC-A, -B, -F, -V and barcode tags for at most
   the requested wait. The first tag claims the read and retires reader mode,
   so a second tag is ignored. The `Ndef` read has a 2-second deadline.
6. The tablet sends one greeting and outcome to the invited loopback port and
   requires the host's acknowledgement. A USB revoke or link loss cuts off the
   original invitation and closes its socket. The worker keeps that resource
   reserved until the original reader and any admitted tag or socket work
   actually retire.

The read ends with `timed_out` after the tag wait. A local cancel or screen
pause before result handoff yields `cancelled`. Clearing authorization before
handoff yields `unauthorized`. If the tablet already claimed a tag, it keeps
ownership of the native read until it returns, then sends the refusal without
tag data. Returning to the screen never restarts the read. An invitation still
waiting for a foreground Activity or permission expires after its wait plus
25 seconds, shortly before the host gives up.

## Desktop control

The GUI's resource workspace shows an **NFC tag** card for the selected tablet
(`gui/src/nfc_panel.rs`). There is no CLI command (T2021 is deferred).

- **Read NFC tag** starts one read for the tablet selected at click time.
  Selecting another tablet later never retargets that read; the card then shows
  "Reading for another tablet." and offers no Stop.
- **Stop NFC read** ends the attempt and releases its controller.
- The card shows the controller status: waiting, unsupported, disabled,
  unauthorized, timed out and failure messages.
- A finished read is copied to the operating system clipboard exactly once.
  Text records (UTF-8 and UTF-16), URI records, absolute URIs and `text/*`
  media become plain text, one line per record. Other records are shown as
  their type and hex payload. Blent never opens, resolves or runs a record.
- Refusals and reads without records are shown but never copied.
- The last result is shown only while its own tablet is selected.
- Connections without an available NFC transport show
  "NFC reading is unavailable for this connection." and cannot start a read.

## Verified platform capabilities

On September 30, read-only queries against the connected RugKing Pad 2 Pro
(Android API 36) returned `android.hardware.nfc`, `android.hardware.nfc.any`,
`android.hardware.nfc.hce` and `android.hardware.nfc.uicc`, and
`service check nfc` reported the NFC service. On December 3, `dumpsys nfc`
reported `mState=off`, meaning NFC was switched off in the tablet settings.
These queries establish advertised hardware and service presence. They do not
show a successful tag read.

Android's reader mode is available from API 19 and works only for a foreground
Activity. It temporarily changes NFC operation, including card-emulation
availability, so the reader must be disabled when the read ends or the Activity
pauses. [NfcAdapter reference](https://developer.android.com/reference/android/nfc/NfcAdapter#enableReaderMode(android.app.Activity,%20android.nfc.NfcAdapter.ReaderCallback,%20int,%20android.os.Bundle)).

The `Ndef` API reads structured tag messages off the main thread. It can return
an empty message, or fail when a tag leaves, a read is malformed or IO is
cancelled. Closing its connection from another thread cancels a blocked read.
The contract gives each of these outcomes its own status.
[Ndef reference](https://developer.android.com/reference/android/nfc/tech/Ndef#getNdefMessage()).
Non-NDEF technologies need their own protocol handling. Tag writing and card
emulation are separate operations, outside this read-only feature.
[Advanced NFC overview](https://developer.android.com/develop/connectivity/nfc/advanced-nfc).

## Remaining work and acceptance

The [Tablet NFC sharing backlog](https://github.com/geraldo-netto/blent/blob/configurable-input-devices/TODO.md#tablet-nfc-sharing)
tracks the remaining steps:

T1665 tracks physical acceptance. Hosted tests cover bounded NFC data and
refusals, the Linux host and Android mux exchange, and exact cleanup on Stop or
connection loss.

Native acceptance requires a matched build pair, NFC enabled on a supported
tablet, identified physical tags and someone to present them. Exercise ADB and
paired direct USB with a real cable. The checks are:

- Compare the delivered records with the tag's contents.
- Remove a tag during reading.
- Stop a pending read.
- Verify that the reader is retired.
- Never write to or format a tag.
